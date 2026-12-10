//! Native GTK 3 controls. The window never loads or decodes an animation.
use asca_wallpaper::settings::{Selection, is_animation, library};
use std::{
    ffi::{CStr, CString, c_char, c_int, c_uint, c_ulong, c_void},
    fs, io,
    path::Path,
    process::{Command, ExitCode},
    ptr,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

type Object = *mut c_void;
type Signal = extern "C" fn(Object, Object);
const UNIT: &str = "asca-wallpaper.service";
const APP_ID: &CStr = c"local.asca.Wallpaper";
const UI: &CStr = c"<?xml version='1.0' encoding='UTF-8'?>\
<interface>
  <requires lib='gtk+' version='3.22'/>
  <object class='GtkApplicationWindow' id='window'>
    <property name='title'>ASCII Wallpaper</property>
    <property name='icon-name'>preferences-desktop-wallpaper</property>
    <property name='default-width'>424</property>
    <property name='resizable'>False</property>
    <child type='titlebar'>
      <object class='GtkHeaderBar'>
        <property name='title'>ASCII Wallpaper</property>
        <property name='show-close-button'>True</property>
      </object>
    </child>
    <child>
      <object class='GtkBox'>
        <property name='orientation'>vertical</property>
        <property name='margin'>24</property>
        <property name='spacing'>16</property>
        <child>
          <object class='GtkGrid'>
            <property name='row-spacing'>10</property>
            <property name='column-spacing'>18</property>
            <child>
              <object class='GtkLabel'>
                <property name='label'>_Animation</property>
                <property name='use-underline'>True</property>
                <property name='mnemonic-widget'>animation</property>
                <property name='xalign'>0</property>
              </object>
              <packing><property name='left-attach'>0</property><property name='top-attach'>0</property></packing>
            </child>
            <child>
              <object class='GtkComboBoxText' id='animation'>
                <property name='hexpand'>True</property>
              </object>
              <packing><property name='left-attach'>1</property><property name='top-attach'>0</property></packing>
            </child>
            <child>
              <object class='GtkLabel'>
                <property name='label'>_Frame rate cap</property>
                <property name='use-underline'>True</property>
                <property name='mnemonic-widget'>fps</property>
                <property name='xalign'>0</property>
              </object>
              <packing><property name='left-attach'>0</property><property name='top-attach'>1</property></packing>
            </child>
            <child>
              <object class='GtkComboBoxText' id='fps'>
                <items><item id='30'>30 FPS</item><item id='60'>60 FPS</item><item id='90'>90 FPS</item></items>
              </object>
              <packing><property name='left-attach'>1</property><property name='top-attach'>1</property></packing>
            </child>
          </object>
        </child>
        <child><object class='GtkSeparator'/></child>
        <child>
          <object class='GtkBox'>
            <property name='spacing'>12</property>
            <child>
              <object class='GtkLabel' id='status'>
                <property name='xalign'>0</property>
                <property name='wrap'>True</property>
                <property name='hexpand'>True</property>
                <style><class name='dim-label'/></style>
              </object>
            </child>
            <child>
              <object class='GtkButton' id='apply'>
                <property name='label'>_Apply</property>
                <property name='use-underline'>True</property>
                <property name='valign'>center</property>
                <style><class name='suggested-action'/></style>
              </object>
            </child>
          </object>
        </child>
      </object>
    </child>
  </object>
</interface>";

#[link(name = "gtk-3")]
unsafe extern "C" {
    fn gtk_application_new(app_id: *const c_char, flags: c_uint) -> Object;
    fn gtk_application_get_active_window(app: Object) -> Object;
    fn gtk_builder_new_from_string(data: *const c_char, len: isize) -> Object;
    fn gtk_builder_get_object(builder: Object, name: *const c_char) -> Object;
    fn gtk_window_set_application(window: Object, app: Object);
    fn gtk_window_present(window: Object);
    fn gtk_widget_show_all(widget: Object);
    fn gtk_widget_set_sensitive(widget: Object, sensitive: c_int);
    fn gtk_combo_box_text_append(combo: Object, id: *const c_char, label: *const c_char);
    fn gtk_combo_box_set_active_id(combo: Object, id: *const c_char) -> c_int;
    fn gtk_combo_box_set_active(combo: Object, index: c_int);
    fn gtk_combo_box_get_active_id(combo: Object) -> *const c_char;
    fn gtk_label_set_text(label: Object, text: *const c_char);
}

#[link(name = "gio-2.0")]
unsafe extern "C" {
    fn g_application_run(app: Object, argc: c_int, argv: *mut *mut c_char) -> c_int;
    fn g_application_hold(app: Object);
    fn g_application_release(app: Object);
    fn g_application_get_is_busy(app: Object) -> c_int;
    fn g_application_mark_busy(app: Object);
    fn g_application_unmark_busy(app: Object);
}

#[link(name = "gobject-2.0")]
unsafe extern "C" {
    fn g_signal_connect_data(
        object: Object,
        signal: *const c_char,
        callback: Signal,
        data: Object,
        destroy: Option<extern "C" fn(Object, Object)>,
        flags: c_uint,
    ) -> c_ulong;
    fn g_object_ref(object: Object) -> Object;
    fn g_object_unref(object: Object);
}

#[link(name = "glib-2.0")]
unsafe extern "C" {
    fn g_timeout_add(
        interval: c_uint,
        callback: extern "C" fn(Object) -> c_int,
        data: Object,
    ) -> c_uint;
}

struct Controls {
    app: Object,
    window: Object,
    animation: Object,
    fps: Object,
    status: Object,
}

struct Pending {
    app: Object,
    window: Object,
    status: Object,
    result: Receiver<io::Result<String>>,
}

fn main() -> ExitCode {
    // GTK owns the event loop and all widget access stays on this thread.
    unsafe {
        let app = gtk_application_new(APP_ID.as_ptr(), 0);
        g_signal_connect_data(
            app,
            c"activate".as_ptr(),
            activate,
            ptr::null_mut(),
            None,
            0,
        );
        let exit = g_application_run(app, 0, ptr::null_mut());
        g_object_unref(app);
        ExitCode::from(exit as u8)
    }
}

extern "C" fn activate(app: Object, _: Object) {
    thread::spawn(|| {
        if let Err(error) = Command::new("asca-wallpaper-rescan").status() {
            eprintln!("Could not start the ASCA palette scan. {error}");
        }
    });

    // The builder IDs refer to widgets of the declared types in the embedded interface.
    unsafe {
        let existing = gtk_application_get_active_window(app);
        if !existing.is_null() {
            gtk_window_present(existing);
            return;
        }
        let builder = gtk_builder_new_from_string(UI.as_ptr(), -1);
        let get = |id: &CStr| gtk_builder_get_object(builder, id.as_ptr());
        let controls = Box::new(Controls {
            app,
            window: get(c"window"),
            animation: get(c"animation"),
            fps: get(c"fps"),
            status: get(c"status"),
        });
        let apply = get(c"apply");
        let window = controls.window;
        let selection = Selection::read();
        let current = selection.as_ref().cloned().unwrap_or_default();
        let fps = CString::new(current.fps.to_string()).unwrap();
        gtk_combo_box_set_active_id(controls.fps, fps.as_ptr());
        match animations() {
            Ok(names) if !names.is_empty() => {
                for name in names {
                    let label = CString::new(display_name(&name)).unwrap();
                    let id = CString::new(name).unwrap();
                    gtk_combo_box_text_append(controls.animation, id.as_ptr(), label.as_ptr());
                }
                let id = CString::new(current.animation.as_str()).unwrap();
                if gtk_combo_box_set_active_id(controls.animation, id.as_ptr()) == 0 {
                    gtk_combo_box_set_active(controls.animation, 0);
                }
                let status = match selection {
                    Err(error) => format!("Could not read settings. {error}"),
                    Ok(_) if player_running() => playing(&current),
                    Ok(_) => "Wallpaper is stopped".into(),
                };
                set_status(controls.status, &status);
            }
            Ok(_) => {
                set_status(controls.status, "No ASCA animations found");
                gtk_widget_set_sensitive(apply, 0);
            }
            Err(error) => {
                set_status(
                    controls.status,
                    &format!("Could not open animation library. {error}"),
                );
                gtk_widget_set_sensitive(apply, 0);
            }
        }
        g_signal_connect_data(
            apply,
            c"clicked".as_ptr(),
            apply_clicked,
            Box::into_raw(controls).cast(),
            Some(drop_controls),
            0,
        );
        gtk_window_set_application(window, app);
        gtk_widget_show_all(window);
        gtk_window_present(window);
        g_object_unref(builder);
    }
}

extern "C" fn drop_controls(data: Object, _: Object) {
    // Signal connection owns this allocation.
    drop(unsafe { Box::from_raw(data.cast::<Controls>()) });
}

extern "C" fn apply_clicked(_: Object, data: Object) {
    unsafe {
        let controls = &*data.cast::<Controls>();
        if g_application_get_is_busy(controls.app) != 0 {
            return;
        }
        let animation = gtk_combo_box_get_active_id(controls.animation);
        let fps = gtk_combo_box_get_active_id(controls.fps);
        if animation.is_null() || fps.is_null() {
            return;
        }
        let animation = CStr::from_ptr(animation).to_string_lossy().into_owned();
        let Some(fps) = CStr::from_ptr(fps)
            .to_str()
            .ok()
            .and_then(|fps| fps.parse().ok())
        else {
            return;
        };
        let selection = Selection { animation, fps };
        let (sender, result) = mpsc::channel();
        if let Err(error) = thread::Builder::new().spawn(move || {
            let _ = sender.send(apply_selection(&selection));
        }) {
            set_status(
                controls.status,
                &format!("Could not apply settings. {error}"),
            );
            return;
        }
        set_status(controls.status, "Applying…");
        gtk_widget_set_sensitive(controls.window, 0);
        // Keep the application and widgets alive if the window closes during a restart.
        g_application_hold(controls.app);
        g_application_mark_busy(controls.app);
        let pending = Box::new(Pending {
            app: controls.app,
            window: g_object_ref(controls.window),
            status: g_object_ref(controls.status),
            result,
        });
        g_timeout_add(40, finish_apply, Box::into_raw(pending).cast());
    }
}

extern "C" fn finish_apply(data: Object) -> c_int {
    unsafe {
        let pending = &*data.cast::<Pending>();
        let message = match pending.result.try_recv() {
            Ok(Ok(text)) => text,
            Ok(Err(error)) => format!("Could not apply settings. {error}"),
            Err(TryRecvError::Empty) => return 1,
            Err(TryRecvError::Disconnected) => "Could not apply settings".into(),
        };
        set_status(pending.status, &message);
        gtk_widget_set_sensitive(pending.window, 1);
        g_object_unref(pending.status);
        g_object_unref(pending.window);
        g_application_unmark_busy(pending.app);
        g_application_release(pending.app);
        drop(Box::from_raw(data.cast::<Pending>()));
        0
    }
}

unsafe fn set_status(label: Object, text: &str) {
    let text = CString::new(text.replace('\0', "�")).unwrap();
    unsafe {
        gtk_label_set_text(label, text.as_ptr());
    }
}

fn animations() -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(library()?)? {
        let entry = entry?;
        if let Ok(name) = entry.file_name().into_string()
            && is_animation(&name)
            && entry.path().is_file()
        {
            names.push(name);
        }
    }
    names.sort_unstable();
    Ok(names)
}

fn display_name(file: &str) -> String {
    let stem = Path::new(file)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(file);
    let name =
        stem.rsplit_once('-')
            .map_or(stem, |(name, suffix)| match suffix.strip_suffix("fps") {
                Some(rate) if rate.parse::<u16>().is_ok() => name,
                _ => stem,
            });
    name.split(['-', '_'])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .unwrap()
                .to_uppercase()
                .chain(chars)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn playing(selection: &Selection) -> String {
    format!(
        "Playing {} · {} FPS cap",
        display_name(&selection.animation),
        selection.fps
    )
}

fn player_running() -> bool {
    Command::new("systemctl")
        .args(["--user", "--quiet", "is-active", UNIT])
        .output()
        .is_ok_and(|output| output.status.success())
}

fn restart_player() -> io::Result<()> {
    let output = Command::new("systemctl")
        .args(["--user", "restart", UNIT])
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    Err(io::Error::other(
        error
            .lines()
            .next()
            .unwrap_or("Wallpaper player failed to start"),
    ))
}

fn apply_selection(selection: &Selection) -> io::Result<String> {
    if !library()?.join(&selection.animation).is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Animation file is missing",
        ));
    }
    let previous = Selection::read().ok();
    let was_running = player_running();
    if was_running && previous.as_ref() == Some(selection) {
        return Ok(playing(selection));
    }
    selection.save()?;
    if let Err(error) = restart_player() {
        if let Some(previous) = previous {
            previous.save()?;
            if was_running {
                restart_player().map_err(|restore| {
                    io::Error::other(format!("{error}\nCould not restore playback. {restore}"))
                })?;
            }
        }
        return Err(error);
    }
    Ok(playing(selection))
}
