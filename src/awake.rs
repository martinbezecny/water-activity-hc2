//! Keeps the computer from sleeping while a measurement is live.
//!
//! Run times come from the monotonic clock, which stops while the system is
//! suspended. A suspend during a run would make a gap shorter than the real time.

use std::sync::mpsc;

/// Holds a request to keep the computer awake until the returned value is dropped.
pub trait KeepAwake {
    fn hold(&self) -> Box<dyn std::any::Any>;
}

/// Makes no request. The default until the desktop entry point installs
/// [`SystemKeepAwake`], so tests never change the power settings.
pub struct NoKeepAwake;

impl KeepAwake for NoKeepAwake {
    fn hold(&self) -> Box<dyn std::any::Any> {
        Box::new(())
    }
}

/// Linux: a systemd-logind `sleep:idle` block inhibitor. Windows:
/// `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)`. The display can
/// still turn off.
///
/// The request is made and held on its own thread, so the window never waits for
/// D-Bus. If the system refuses the request, the measurement continues without it.
pub struct SystemKeepAwake;

impl KeepAwake for SystemKeepAwake {
    fn hold(&self) -> Box<dyn std::any::Any> {
        let (release, released) = mpsc::channel::<()>();
        let spawned = std::thread::Builder::new()
            .name("keep-awake".to_owned())
            .spawn(move || {
                let _request = request();
                // Returns when the sender is dropped.
                let _ = released.recv();
            });
        drop(spawned);
        Box::new(release)
    }
}

/// The open inhibitor file descriptor; closing it ends the inhibitor.
#[cfg(target_os = "linux")]
fn request() -> Option<zbus::zvariant::OwnedFd> {
    let connection = zbus::blocking::Connection::system().ok()?;
    let reply = connection
        .call_method(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1",
            Some("org.freedesktop.login1.Manager"),
            "Inhibit",
            &(
                "sleep:idle",
                crate::app::APP_TITLE,
                "A measurement is running",
                "block",
            ),
        )
        .ok()?;
    reply.body().deserialize().ok()
}

#[cfg(windows)]
mod windows {
    pub const ES_CONTINUOUS: u32 = 0x8000_0000;
    pub const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn SetThreadExecutionState(flags: u32) -> u32;
    }
}

/// The execution state belongs to the calling thread. Dropping the value clears it.
#[cfg(windows)]
fn request() -> Option<impl Drop> {
    struct Request;
    impl Drop for Request {
        fn drop(&mut self) {
            // SAFETY: the call takes flags only and has no memory effects.
            unsafe { windows::SetThreadExecutionState(windows::ES_CONTINUOUS) };
        }
    }
    // SAFETY: as above.
    let previous = unsafe {
        windows::SetThreadExecutionState(windows::ES_CONTINUOUS | windows::ES_SYSTEM_REQUIRED)
    };
    (previous != 0).then_some(Request)
}

#[cfg(not(any(target_os = "linux", windows)))]
fn request() -> Option<()> {
    None
}
