//! Desktop integration tests. Headless tests cover pure logic; the ignored manual test requires
//! an X11 display and a synthetic Ctrl+Alt+Space key event.

use std::sync::mpsc;
use std::time::Duration;

use hearth::desktop::{DesktopEvent, WindowState, load_window_state, save_window_state};
use tempfile::tempdir;

#[test]
fn window_state_persists_through_public_api() {
    let dir = tempdir().unwrap();
    save_window_state(
        dir.path(),
        WindowState {
            width: 1100,
            height: 720,
            x: Some(40),
            y: Some(60),
        },
    )
    .unwrap();
    let loaded = load_window_state(dir.path()).unwrap();
    assert_eq!(loaded.width, 1100);
    assert_eq!(loaded.height, 720);
    assert_eq!(loaded.x, Some(40));
    assert_eq!(loaded.y, Some(60));
}

#[test]
#[ignore = "manual X11 probe: requires DISPLAY and sending Ctrl+Alt+Space from another process"]
fn manual_global_shortcut_probe() {
    let (tx, rx) = mpsc::channel();
    match hearth::desktop::start_global_shortcut(tx) {
        Ok(handle) => {
            eprintln!("SHORTCUT_READY");
            match rx.recv_timeout(Duration::from_secs(6)) {
                Ok(event) => eprintln!("SHORTCUT_EVENT={event:?}"),
                Err(err) => eprintln!("SHORTCUT_NO_EVENT={err}"),
            }
            drop(handle);
        }
        Err(err) => eprintln!("SHORTCUT_ERROR={err}"),
    }
    let _ = DesktopEvent::Show;
}
