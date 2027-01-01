//! Closing ends within its limit, whatever holds it (task #472; NFR-REL-01, US-06;
//! architecture §3.4, *When the launch folder does not answer at once*, "Closing needs a
//! limit of its own").
//!
//! One test for each place that can hold a close. The place is held by the test, or by a
//! hook that blocks until released, and the limit is injected. Nothing goes by the clock:
//! the hold stands until the close has been seen to end, and [`unheld`] fails a close that
//! waits for the hold, instead of hanging.

use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::{AppState, CLOSE_LIMIT, CLOSING_FLUSH_DEADLINE, OpenHooks, Stage};
use crate::cli::Boot;
use crate::ipc::{FlushAckArgs, OpenVaultArgs};
use crate::settings::Settings;
use crate::startup::Startup;

const SHORT: Duration = Duration::from_millis(1);
const NEVER: Duration = Duration::from_secs(3600);

fn folder(name: &str) -> crate::TestDir {
    let dir = crate::test_temp_dir().join(format!("serat-app-close-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("fixture");
    std::fs::write(dir.join("a.md"), "# a\n").expect("fixture");
    crate::TestDir::new(dir)
}

/// `work`'s result, which must not wait for what the test holds. No passing run comes near
/// the bound.
fn unheld<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, finished) = channel();
    std::thread::spawn(move || done.send(work()));
    finished
        .recv_timeout(Duration::from_secs(30))
        .expect("the close waits for what is held")
}

/// A hook that blocks its first caller until the sender is used or dropped.
fn held() -> (Arc<dyn Fn() + Send + Sync>, Receiver<()>, Sender<()>) {
    let (enter, entered) = channel();
    let (release, released) = channel::<()>();
    let waiting = Mutex::new(Some(released));
    let hook = Arc::new(move || {
        let first = waiting.lock().expect("hold").take();
        if let Some(released) = first {
            let _ = enter.send(());
            let _ = released.recv();
        }
    });
    (hook, entered, release)
}

/// An open vault, with an editor that says at once that nothing is unsaved.
fn opened(dir: &Path, hooks: OpenHooks) -> Arc<AppState> {
    let state = AppState::with_settings(
        Arc::new(Startup::begin()),
        Boot::default(),
        Settings::default(),
    )
    .with_open_hooks(hooks);
    let state = Arc::new(state);
    state
        .open_vault(OpenVaultArgs {
            root: dir.display().to_string(),
        })
        .expect("open");
    let acking = Arc::downgrade(&state);
    state.events.install_closing(move |event| {
        if let Some(state) = acking.upgrade() {
            state.flush_ack(&FlushAckArgs {
                vault_id: event.vault_id.clone(),
                attempt: event.attempt,
                saved: true,
            });
        }
        true
    });
    state
}

fn limit(limit: Duration) -> OpenHooks {
    OpenHooks {
        close_limit: Some(limit),
        ..OpenHooks::default()
    }
}

/// Ask for the close, and return once the window has been destroyed.
fn close_window(state: &Arc<AppState>) {
    let (destroyed, closed) = channel();
    assert!(crate::on_close_requested(state, move || {
        let _ = destroyed.send(());
    }));
    unheld(move || closed.recv().expect("destroyed"));
}

/// `RunEvent::Exit` as `run` does it.
fn exit(state: &Arc<AppState>) {
    let state = Arc::clone(state);
    unheld(move || crate::close_with_deadline(&state, state.close_time_left()));
}

#[test]
fn the_flush_keeps_its_two_seconds_inside_the_eight() {
    assert_eq!(CLOSE_LIMIT, Duration::from_secs(8));
    assert_eq!(CLOSING_FLUSH_DEADLINE, Duration::from_secs(2));
}

#[test]
fn with_nothing_held_the_window_goes_after_the_vault_has_closed() {
    let dir = folder("free");
    let state = opened(&dir, limit(NEVER));
    close_window(&state);
    assert_eq!(state.vault_id(), None);
    exit(&state);
}

/// A switch or an open under `opening`, for example one that installs on a folder that has
/// stopped answering.
#[test]
fn a_held_opening_lock_holds_neither_the_window_nor_the_exit() {
    let dir = folder("opening");
    let state = opened(&dir, limit(SHORT));
    let opening = state.lock_opening();
    close_window(&state);
    assert!(state.vault_id().is_some(), "the close is still waiting");
    exit(&state);
    drop(opening);
}

/// A save that hangs holds the open vault's lock shared; the close takes it exclusively.
#[test]
fn a_save_that_hangs_holds_neither_the_window_nor_the_exit() {
    let dir = folder("save");
    let state = opened(&dir, limit(SHORT));
    let saving = state.open_lock();
    close_window(&state);
    exit(&state);
    drop(saving);
}

/// `IndexHandle::close` waits for the writer without a limit of its own. The handle's slot
/// stands for the writer here: the close cannot get past it.
#[test]
fn a_held_index_close_holds_neither_the_window_nor_the_exit() {
    let dir = folder("index");
    let state = opened(&dir, limit(SHORT));
    let slot = Arc::clone(&state.open_lock().as_ref().expect("open").index_handle);
    let held = slot.lock().expect("slot");
    close_window(&state);
    exit(&state);
    drop(held);
}

/// The vault thread, which `close_vault` gives five seconds.
#[test]
fn a_held_vault_thread_holds_neither_the_window_nor_the_exit() {
    let dir = folder("walk");
    let (hold, entered, release) = held();
    let hooks = OpenHooks {
        on_stage: Some(Arc::new(move |_: Stage| hold())),
        ..limit(SHORT)
    };
    let state = opened(&dir, hooks);
    entered.recv().expect("the vault thread is held");
    close_window(&state);
    exit(&state);
    drop(release);
}

/// The switcher's thread, on a `history.json` that does not answer.
#[test]
fn a_held_switcher_holds_neither_the_window_nor_the_exit() {
    let dir = folder("switcher");
    let (hold, entered, release) = held();
    let hooks = OpenHooks {
        record_load: Some((Arc::new(move |_: &Path| hold()), NEVER)),
        ..limit(SHORT)
    };
    let state = opened(&dir, hooks);
    entered.recv().expect("the load is held");
    close_window(&state);
    exit(&state);
    drop(release);
}

/// A state dropped without `close_vault` joins the same threads.
#[test]
fn dropping_the_state_does_not_wait_for_a_held_thread() {
    for switcher in [false, true] {
        let dir = folder(if switcher {
            "drop-switcher"
        } else {
            "drop-walk"
        });
        let (hold, entered, release) = held();
        let mut hooks = limit(SHORT);
        if switcher {
            hooks.record_load = Some((Arc::new(move |_: &Path| hold()), NEVER));
        } else {
            hooks.on_stage = Some(Arc::new(move |_: Stage| hold()));
        }
        let state = opened(&dir, hooks);
        entered.recv().expect("held");
        unheld(move || drop(state));
        drop(release);
    }
}

/// An exit that no close request came before starts the limit itself.
#[test]
fn an_exit_without_a_close_request_has_the_limit_too() {
    let dir = folder("exit");
    let state = opened(&dir, limit(SHORT));
    let opening = state.lock_opening();
    exit(&state);
    drop(opening);
}

/// One limit for all of it: what the request used up is not given to the exit again.
#[test]
fn the_exit_has_only_what_is_left_of_the_limit() {
    let dir = folder("left");
    let state = opened(&dir, limit(NEVER));
    let first = state.close_time_left();
    assert!(first <= NEVER);
    assert!(state.close_time_left() <= first);
    // A limit that has run out stays run out.
    let spent = opened(&folder("spent"), limit(Duration::ZERO));
    assert_eq!(spent.close_time_left(), Duration::ZERO);
    assert_eq!(spent.close_time_left(), Duration::ZERO);
}
