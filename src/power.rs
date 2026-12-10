//! Listen to the Linux Power Profiles service on the system bus.
use std::{
    cell::Cell,
    ffi::{CStr, CString, c_char, c_int, c_void},
    io, ptr,
    time::Duration,
};

type Bus = *mut c_void;
type Callback = extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> c_int;

const PROFILES: [(&CStr, &CStr); 2] = [
    (c"org.freedesktop.UPower.PowerProfiles", c"/org/freedesktop/UPower/PowerProfiles"),
    (c"net.hadess.PowerProfiles", c"/net/hadess/PowerProfiles"),
];

#[link(name = "systemd")]
unsafe extern "C" {
    fn sd_bus_open_system(bus: *mut Bus) -> c_int;
    fn sd_bus_unref(bus: Bus) -> Bus;
    fn sd_bus_set_method_call_timeout(bus: Bus, usec: u64) -> c_int;
    fn sd_bus_add_match(bus: Bus, slot: *mut *mut c_void, rule: *const c_char,
        handler: Callback, data: *mut c_void) -> c_int;
    fn sd_bus_get_property_string(bus: Bus, destination: *const c_char, path: *const c_char,
        interface: *const c_char, property: *const c_char, error: *mut c_void,
        value: *mut *mut c_char) -> c_int;
    fn sd_bus_get_fd(bus: Bus) -> c_int;
    fn sd_bus_get_events(bus: Bus) -> c_int;
    fn sd_bus_get_timeout(bus: Bus, usec: *mut u64) -> c_int;
    fn sd_bus_process(bus: Bus, message: *mut *mut c_void) -> c_int;
}

pub struct PowerMonitor {
    bus: Bus,
    // sd-bus calls the match handlers on this thread. The allocation stays put until the bus is dropped.
    changed: Box<Cell<bool>>,
    pub paused: bool,
}

impl PowerMonitor {
    pub fn connect() -> io::Result<Self> {
        let mut bus = ptr::null_mut();
        check(unsafe { sd_bus_open_system(&mut bus) })?;
        let mut monitor = Self { bus, changed: Box::new(Cell::new(true)), paused: false };
        check(unsafe { sd_bus_set_method_call_timeout(bus, 500_000) })?;
        for (name, path) in PROFILES {
            let name = name.to_str().unwrap();
            let path = path.to_str().unwrap();
            monitor.subscribe(format!("type='signal',sender='{name}',path='{path}',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged',arg0='{name}'"))?;
            monitor.subscribe(format!("type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0='{name}'"))?;
        }
        monitor.dispatch()?;
        Ok(monitor)
    }

    fn subscribe(&self, rule: String) -> io::Result<()> {
        let rule = CString::new(rule).unwrap();
        let data = ptr::from_ref(self.changed.as_ref()).cast_mut().cast();
        // A null slot makes the match live as long as the bus.
        check(unsafe { sd_bus_add_match(self.bus, ptr::null_mut(), rule.as_ptr(), mark_changed, data) })?;
        Ok(())
    }

    pub fn dispatch(&mut self) -> io::Result<()> {
        while check(unsafe { sd_bus_process(self.bus, ptr::null_mut()) })? > 0 {}
        if self.changed.replace(false) {
            self.paused = PROFILES.into_iter()
                .find_map(|(name, path)| self.profile_is_saver(name, path))
                .unwrap_or(false);
        }
        Ok(())
    }

    fn profile_is_saver(&self, name: &CStr, path: &CStr) -> Option<bool> {
        unsafe {
            let mut value = ptr::null_mut();
            let result = sd_bus_get_property_string(self.bus, name.as_ptr(), path.as_ptr(),
                name.as_ptr(), c"ActiveProfile".as_ptr(), ptr::null_mut(), &mut value);
            if result < 0 || value.is_null() { return None; }
            let saver = CStr::from_ptr(value) == c"power-saver";
            libc::free(value.cast());
            Some(saver)
        }
    }

    pub fn poll_fd(&self) -> io::Result<libc::pollfd> {
        Ok(libc::pollfd {
            fd: check(unsafe { sd_bus_get_fd(self.bus) })?,
            events: check(unsafe { sd_bus_get_events(self.bus) })? as i16,
            revents: 0,
        })
    }

    pub fn timeout(&self) -> Option<Duration> {
        let mut deadline = u64::MAX;
        let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        if unsafe { sd_bus_get_timeout(self.bus, &mut deadline) } < 0 || deadline == u64::MAX
            || unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) } < 0
        {
            return None;
        }
        let now_us = now.tv_sec as u64 * 1_000_000 + now.tv_nsec as u64 / 1000;
        Some(Duration::from_micros(deadline.saturating_sub(now_us)))
    }
}

impl Drop for PowerMonitor {
    fn drop(&mut self) {
        unsafe { sd_bus_unref(self.bus) };
    }
}

extern "C" fn mark_changed(_: *mut c_void, data: *mut c_void, _: *mut c_void) -> c_int {
    unsafe { &*data.cast::<Cell<bool>>() }.set(true);
    0
}

fn check(value: c_int) -> io::Result<c_int> {
    if value < 0 { Err(io::Error::from_raw_os_error(-value)) } else { Ok(value) }
}
