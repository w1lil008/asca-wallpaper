//! Plays an .asca animation as a Wayland background layer (wlr-layer-shell).
mod asca;
mod colors;
mod gl;
mod power;

use asca_wallpaper::settings;
use khronos_egl as egl;
use std::{error::Error, ffi::OsString, io, os::fd::AsRawFd, ptr, time::{Duration, Instant}};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, backend::WaylandError, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_callback, wl_compositor, wl_region, wl_registry, wl_surface},
};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{self, Layer},
    zwlr_layer_surface_v1::{self, Anchor},
};

const USAGE: &str = "usage: asca-wallpaper [--fps N] [--dump FRAME OUT.ppm] FILE.asca | --managed | --sync-colors | --color-sample FILE.asca";

#[derive(Default)]
struct State { size: Option<(i32, i32)>, frame_done: bool, closed: bool }

fn main() -> Result<(), Box<dyn Error>> {
    let (mut cap, mut dump, mut path) = (None::<f64>, None::<(usize, OsString)>, None);
    let mut args = std::env::args_os().skip(1).peekable();
    match args.peek().and_then(|arg| arg.to_str()) {
        Some("--sync-colors") => {
            args.next();
            if args.peek().is_some() { return Err(USAGE.into()); }
            return Ok(colors::sync()?);
        }
        Some("--color-sample") => {
            args.next();
            let path = args.next().ok_or(USAGE)?;
            if args.peek().is_some() { return Err(USAGE.into()); }
            println!("{}", colors::cached_sample(path.as_ref())?.display());
            return Ok(());
        }
        _ => {}
    }
    let managed = args.peek().is_some_and(|arg| arg == "--managed");
    if managed {
        args.next();
        if args.peek().is_some() { return Err(USAGE.into()); }
        let selection = settings::Selection::read()?;
        cap = Some(f64::from(selection.fps));
        path = Some(settings::library()?.join(selection.animation).into_os_string());
    }
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--fps") => {
                let rate = args.next().and_then(|arg| arg.into_string().ok()).ok_or(USAGE)?;
                cap = Some(rate.parse()?);
            }
            Some("--dump") => {
                let frame = args.next().and_then(|arg| arg.into_string().ok()).ok_or(USAGE)?;
                dump = Some((frame.parse()?, args.next().ok_or(USAGE)?));
            }
            _ => path = Some(a),
        }
    }
    let path = path.ok_or(USAGE)?;
    let (mut anim, atlas) = asca::Anim::open(&path)?;
    let fps = cap.unwrap_or(anim.fps).min(anim.fps);
    if !(fps >= 1.0) || dump.as_ref().is_some_and(|d| d.0 >= anim.frames) {
        return Err(USAGE.into());
    }

    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();
    let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 4..=6, ())?;
    let shell: zwlr_layer_shell_v1::ZwlrLayerShellV1 = globals.bind(&qh, 1..=4, ())?;
    let viewporter: wp_viewporter::WpViewporter = globals.bind(&qh, 1..=1, ())?;

    let surface = compositor.create_surface(&qh, ());
    let layer = shell.get_layer_surface(&surface, None, Layer::Background, "asca-wallpaper".into(), &qh, ());
    layer.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
    layer.set_exclusive_zone(-1);
    // Empty input region: clicks pass through.
    let nothing = compositor.create_region(&qh, ());
    surface.set_input_region(Some(&nothing));
    let viewport = viewporter.get_viewport(&surface, &qh, ());
    surface.commit();
    let mut state = State::default();
    while state.size.is_none() && !state.closed {
        queue.blocking_dispatch(&mut state)?;
    }
    if state.closed { return Err("wallpaper surface closed before configuration".into()); }

    // The buffer is the atlas size (pixel exact); the viewport maps it to the logical screen size.
    let window = wayland_egl::WlEglSurface::new(surface.id(), atlas.w as i32, atlas.h as i32)?;
    let lib = egl::Instance::new(egl::Static);
    let display = unsafe { lib.get_display(conn.backend().display_ptr() as *mut _) }.ok_or("no EGL display")?;
    lib.initialize(display)?;
    lib.bind_api(egl::OPENGL_ES_API)?;
    let config = lib.choose_first_config(display, &[
        egl::SURFACE_TYPE, egl::WINDOW_BIT, egl::RENDERABLE_TYPE, egl::OPENGL_ES3_BIT,
        egl::RED_SIZE, 8, egl::GREEN_SIZE, 8, egl::BLUE_SIZE, 8, egl::NONE,
    ])?.ok_or("no EGL config")?;
    let context = lib.create_context(display, config, None, &[egl::CONTEXT_MAJOR_VERSION, 3, egl::NONE])?;
    let target = unsafe { lib.create_window_surface(display, config, window.ptr() as *mut _, None)? };
    lib.make_current(display, Some(target), Some(target), Some(context))?;
    lib.swap_interval(display, 0)?; // paced below
    let glow = unsafe {
        glow::Context::from_loader_function(|s| lib.get_proc_address(s).map_or(std::ptr::null(), |f| f as *const _))
    };
    let renderer = gl::Renderer::new(glow, &anim, &atlas)?;
    let (w, h) = (atlas.w, atlas.h);
    drop(atlas); // now held by the GPU

    if let Some((frame, out)) = dump {
        anim.seek(frame)?;
        renderer.draw(&anim);
        std::fs::write(out, renderer.ppm(w, h))?;
        return Ok(());
    }

    let mut power = power::PowerMonitor::connect().ok();
    let name = std::path::Path::new(&path).file_name().unwrap_or(&path).to_string_lossy();
    let playing_status = format!("STATUS={name} at {fps} FPS cap");
    let paused_status = format!("STATUS={name} paused (Power Saver, {fps} FPS cap)");
    let mut start = Instant::now();
    let mut paused_since = None;
    let mut applied_size = None;
    let mut next_tick = 0u64; // output frames are numbered at `fps`
    while !state.closed {
        let paused = power.as_ref().is_some_and(|monitor| monitor.paused);
        if paused != paused_since.is_some() {
            if paused {
                paused_since = Some(Instant::now());
            } else if let Some(since) = paused_since.take() {
                start += since.elapsed();
            }
            if managed && next_tick > 0 {
                notify_service(if paused { &paused_status } else { &playing_status })?;
            }
        }

        if next_tick > 0 && (paused || !state.frame_done) {
            if paused && state.size != applied_size && let Some((width, height)) = state.size {
                viewport.set_destination(width, height);
                surface.commit();
                applied_size = state.size;
            }
            // Hidden surfaces and Power Saver both wait for events without decoding new frames.
            wait_for_events(&mut queue, &mut state, &mut power, None)?;
            continue;
        }
        // Wake half a period before the frame is due. The frame callback aligns drawing to vsync.
        let due = start + Duration::from_secs_f64((next_tick as f64 - 0.5).max(0.0) / fps);
        if Instant::now() < due {
            wait_for_events(&mut queue, &mut state, &mut power, Some(due))?;
            continue;
        }
        let tick = if next_tick == 0 { 0 } else {
            next_tick.max((start.elapsed().as_secs_f64() * fps).round() as u64)
        };
        anim.seek((tick as f64 * anim.fps / fps) as usize % anim.frames)?;
        renderer.draw(&anim);
        if state.size != applied_size && let Some((width, height)) = state.size {
            viewport.set_destination(width, height);
            applied_size = state.size;
        }
        state.frame_done = false;
        surface.frame(&qh, ());
        lib.swap_buffers(display, target)?;
        if managed && next_tick == 0 {
            let status = if paused { &paused_status } else { &playing_status };
            notify_service(&format!("READY=1\n{status}"))?;
        }
        next_tick = tick + 1;
        // Decode ahead so the next draw is not delayed past its vsync.
        if !paused {
            anim.seek((next_tick as f64 * anim.fps / fps) as usize % anim.frames)?;
        }
    }
    Ok(())
}

fn wait_for_events(
    queue: &mut EventQueue<State>, state: &mut State, power: &mut Option<power::PowerMonitor>,
    deadline: Option<Instant>,
) -> Result<(), Box<dyn Error>> {
    if queue.dispatch_pending(state)? != 0 { return Ok(()); }
    let Some(read) = queue.prepare_read() else { return Ok(()); };
    let mut wayland = libc::pollfd { fd: read.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
    match queue.flush() {
        Ok(()) => {}
        Err(WaylandError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => wayland.events |= libc::POLLOUT,
        Err(error) => return Err(error.into()),
    }
    let mut bus = libc::pollfd { fd: -1, events: 0, revents: 0 };
    if let Some(monitor) = power {
        match monitor.poll_fd() {
            Ok(fd) => bus = fd,
            Err(_) => { *power = None; return Ok(()); }
        }
    }
    let bus_timeout = power.as_ref().and_then(power::PowerMonitor::timeout);
    let timeout = [deadline.map(|due| due.saturating_duration_since(Instant::now())), bus_timeout]
        .into_iter().flatten().min().map(|duration| libc::timespec {
            tv_sec: duration.as_secs() as libc::time_t,
            tv_nsec: duration.subsec_nanos().into(),
        });
    let timeout_ptr = timeout.as_ref().map_or(ptr::null(), ptr::from_ref);
    let mut fds = [wayland, bus];
    let ready = unsafe { libc::ppoll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout_ptr, ptr::null()) };
    if ready < 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::Interrupted { Ok(()) } else { Err(error.into()) };
    }
    if fds[0].revents & (libc::POLLIN | libc::POLLERR | libc::POLLHUP) != 0 {
        match read.read() {
            Ok(_) => {}
            Err(WaylandError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error.into()),
        }
    } else {
        drop(read);
    }
    queue.dispatch_pending(state)?;

    if (fds[1].revents != 0 || ready == 0 && bus_timeout.is_some())
        && power.as_mut().is_some_and(|monitor| monitor.dispatch().is_err())
    {
        *power = None;
    }
    Ok(())
}

fn notify_service(message: &str) -> std::io::Result<()> {
    use std::os::unix::net::{SocketAddr, UnixDatagram};
    use std::{os::linux::net::SocketAddrExt, os::unix::ffi::OsStrExt};

    if let Some(socket) = std::env::var_os("NOTIFY_SOCKET") {
        let address = match socket.as_bytes().strip_prefix(b"@") {
            Some(name) => SocketAddr::from_abstract_name(name)?,
            None => SocketAddr::from_pathname(socket)?,
        };
        UnixDatagram::unbound()?.send_to_addr(message.as_bytes(), &address)?;
    }
    Ok(())
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, ()> for State {
    fn event(state: &mut Self, layer: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, event: zwlr_layer_surface_v1::Event,
             _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, width, height } => {
                layer.ack_configure(serial);
                state.size = Some((width as i32, height as i32));
            }
            zwlr_layer_surface_v1::Event::Closed => state.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for State {
    fn event(state: &mut Self, _: &wl_callback::WlCallback, _: wl_callback::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        state.frame_done = true;
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection,
             _: &QueueHandle<Self>) {}
}

delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: wl_compositor::WlCompositor);
delegate_noop!(State: wl_region::WlRegion);
delegate_noop!(State: zwlr_layer_shell_v1::ZwlrLayerShellV1);
delegate_noop!(State: wp_viewporter::WpViewporter);
delegate_noop!(State: wp_viewport::WpViewport);
