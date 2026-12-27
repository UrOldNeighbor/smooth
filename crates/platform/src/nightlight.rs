//! Windows Night Light state, read and switched through its CloudStore value.
//!
//! Windows exposes no public API for Night Light. `win-nightlight-lib` decodes
//! the current CloudStore payload, keeps every field it does not model, and
//! stamps writes so Windows applies them. `win-nightlight-watch` registers a
//! registry change notification, so changes from Windows Settings or the
//! schedule arrive without polling.
use std::error::Error as _;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;
use win_nightlight_lib::Nightlight;
use win_nightlight_watch::{ErrorKind, Snapshot, Watcher};

/// One handle for the whole process: it remembers the highest timestamp
/// written, which Windows requires for consecutive changes to be applied.
fn handle() -> MutexGuard<'static, Nightlight> {
    static HANDLE: OnceLock<Mutex<Nightlight>> = OnceLock::new();
    HANDLE.get_or_init(|| Mutex::new(Nightlight::new())).lock().unwrap_or_else(PoisonError::into_inner)
}

fn describe(error: &win_nightlight_lib::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

/// Whether Windows reports Night Light as currently on. `None` means the state
/// could not be read or Night Light is not usable on this device; it must not
/// be shown as on then.
pub fn active() -> Option<bool> {
    let state = handle().read_state().ok()?;
    state.is_usable().then(|| state.is_active())
}

/// Switch Night Light between on and off without touching the schedule,
/// color temperature, preview or any other stored field. Returns the state
/// read back from Windows after the write.
pub fn toggle() -> Result<bool, String> {
    let nightlight = handle();
    let before = nightlight.read_state().map_err(|e| describe(&e))?;
    if !before.is_usable() {
        return Err("Night Light is not usable on this device".into());
    }
    let expected = nightlight.toggle().map_err(|e| describe(&e))?;
    let after = nightlight.read_state().map_err(|e| describe(&e))?;
    if !after.is_usable() || after.is_active() != expected {
        return Err("Windows did not keep the Night Light state".into());
    }
    Ok(after.is_active())
}

/// Call `changed` whenever Windows changes Night Light's state, including
/// changes made in Windows Settings, by the schedule, or by `toggle` here.
/// One thread waits on a registry event; there is no periodic registry read.
pub fn watch(changed: impl Fn() + Send + 'static) {
    crate::util::thread("night light", move || {
        const OPEN_RETRY: Duration = Duration::from_secs(30);
        const NOTIFY_RETRY: Duration = Duration::from_secs(5);
        const WAIT: Duration = Duration::from_secs(24 * 60 * 60);
        loop {
            let retry = match Watcher::state() {
                Ok(watcher) => {
                    // Catch a change between the initial read and registration.
                    changed();
                    loop {
                        match watcher.wait_timeout(WAIT) {
                            Ok(Some(Snapshot::State(_))) => changed(),
                            Ok(_) => {}
                            // A failed read leaves the notification registered.
                            Err(e) if e.kind() == ErrorKind::Read => changed(),
                            Err(_) => {
                                changed();
                                break;
                            }
                        }
                    }
                    NOTIFY_RETRY
                }
                Err(_) => {
                    // The key may appear later; check slowly, never in a tight loop.
                    changed();
                    OPEN_RETRY
                }
            };
            std::thread::sleep(retry);
        }
    });
}

#[cfg(test)]
mod tests {
    use win_nightlight_lib::State;

    const INACTIVE: &[u8] = &[
        0x43, 0x42, 0x01, 0x00, 0x0A, 0x02, 0x01, 0x00, 0x2A, 0x06, 0x89, 0x95, 0xFC, 0xBE, 0x06, 0x2A, 0x2B, 0x0E, 0x13, 0x43, 0x42, 0x01, 0x00, 0xD0, 0x0A, 0x02, 0xC6, 0x14, 0xA9, 0xF6, 0xE2, 0xD3,
        0xEF, 0xEA, 0xE6, 0xED, 0x01, 0x00, 0x00, 0x00, 0x00,
    ];
    const ACTIVE: &[u8] = &[
        0x43, 0x42, 0x01, 0x00, 0x0A, 0x02, 0x01, 0x00, 0x2A, 0x06, 0x89, 0x95, 0xFC, 0xBE, 0x06, 0x2A, 0x2B, 0x0E, 0x15, 0x43, 0x42, 0x01, 0x00, 0x10, 0x00, 0xD0, 0x0A, 0x02, 0xC6, 0x14, 0xA9, 0xF6,
        0xE2, 0xD3, 0xEF, 0xEA, 0xE6, 0xED, 0x01, 0x00, 0x00, 0x00, 0x00,
    ];
    const ACTIVE_WITH_UNKNOWN_FIELD: &[u8] = &[
        0x43, 0x42, 0x01, 0x00, 0x0A, 0x02, 0x01, 0x00, 0x2A, 0x06, 0x89, 0x95, 0xFC, 0xBE, 0x06, 0x2A, 0x2B, 0x0E, 0x17, 0x43, 0x42, 0x01, 0x00, 0x10, 0x00, 0xA2, 0x01, 0xD0, 0x0A, 0x02, 0xC6, 0x14,
        0xA9, 0xF6, 0xE2, 0xD3, 0xEF, 0xEA, 0xE6, 0xED, 0x01, 0x00, 0x00, 0x00, 0x00,
    ];

    #[test]
    fn reads_windows_state_and_keeps_unknown_fields() {
        let off = State::from_bytes(INACTIVE).unwrap();
        assert!(!off.is_active());
        assert!(off.is_usable());
        assert_eq!(off.to_bytes().unwrap(), INACTIVE);

        let on = State::from_bytes(ACTIVE).unwrap();
        assert!(on.is_active());
        assert_eq!(on.to_bytes().unwrap(), ACTIVE);

        let unknown = State::from_bytes(ACTIVE_WITH_UNKNOWN_FIELD).unwrap();
        assert!(unknown.is_active());
        assert_eq!(unknown.to_bytes().unwrap(), ACTIVE_WITH_UNKNOWN_FIELD);
    }
}
