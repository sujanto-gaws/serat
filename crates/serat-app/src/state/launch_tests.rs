//! The open at launch against a folder that does not answer (task #468; NFR-PRF-01,
//! FR-VLT-01, NFR-USE-02, US-01; architecture §3.4, *When the launch folder does not
//! answer at once*, tests 1 to 9).
//!
//! No test goes by the clock. A folder is "held" by a hook that blocks until the test
//! releases it; the limit is then short, so the window goes ahead, and otherwise it is
//! an hour, so that it cannot. Test 9's merge and test 10 are in `switcher.rs`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::{AppState, AskHook, FailAt, LaunchOpen, OpenHooks};
use crate::cli::Boot;
use crate::ipc::{IpcError, LaunchEnd};
use crate::settings::Settings;
use crate::startup::Startup;

const SHORT: Duration = Duration::from_millis(1);
const NEVER: Duration = Duration::from_secs(3600);

/// `work`'s result. What it does must not wait for the held folder: if it does, the test
/// fails here and does not hang. No passing run comes near the bound.
fn unheld<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, finished) = channel();
    std::thread::spawn(move || done.send(work()));
    finished
        .recv_timeout(Duration::from_secs(30))
        .expect("it waits for the held folder")
}

/// A fresh vault with one note, `a.md`.
fn folder(name: &str) -> crate::TestDir {
    let dir =
        crate::test_temp_dir().join(format!("serat-app-launch-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("fixture");
    std::fs::write(dir.join("a.md"), "# a\n").expect("fixture");
    crate::TestDir::new(dir)
}

/// Holds the first caller of its hook, for `held`'s paths only, until released.
struct Gate {
    hook: AskHook,
    entered: Receiver<()>,
    release: Sender<()>,
}

fn gate(held: &Path) -> Gate {
    let (enter, entered) = channel();
    let (release, released) = channel::<()>();
    let released = Mutex::new(released);
    let held = held.to_path_buf();
    let taken = AtomicBool::new(false);
    let hook: AskHook = Arc::new(move |path: &Path| {
        // The switcher names the canonical root.
        let same = path == held || held.canonicalize().is_ok_and(|held| path == held);
        if same && !taken.swap(true, Ordering::SeqCst) {
            let _ = enter.send(());
            let _ = released.lock().expect("released").recv();
        }
    });
    Gate {
        hook,
        entered,
        release,
    }
}

struct Seen {
    opened: Arc<AtomicUsize>,
}

fn build(remembered: Option<&Path>, boot: Boot, hooks: OpenHooks) -> (Arc<AppState>, Seen) {
    let settings = Settings {
        last_vault: remembered.map(|path| path.display().to_string()),
        ..Settings::default()
    };
    let state =
        AppState::with_settings(Arc::new(Startup::begin()), boot, settings).with_open_hooks(hooks);
    let state = Arc::new(state);
    saving_page(&state);
    (
        state,
        Seen {
            opened: Arc::default(),
        },
    )
}

/// A page with nothing unsaved: a switch's flush is acked at once.
fn saving_page(state: &Arc<AppState>) {
    let acking = Arc::downgrade(state);
    state.events.install_closing(move |event| {
        if let Some(state) = acking.upgrade() {
            state.flush_ack(&crate::ipc::FlushAckArgs {
                vault_id: event.vault_id.clone(),
                attempt: event.attempt,
                saved: true,
            });
        }
        true
    });
}

/// What `setup` does: wait, and only then point `vault://opened` somewhere.
fn launch(state: &Arc<AppState>, seen: &Seen) -> LaunchOpen {
    let launch = state.open_at_launch();
    let count = Arc::clone(&seen.opened);
    state.events.install_opened(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
    });
    launch
}

fn held_ask(gate: &Gate) -> OpenHooks {
    OpenHooks {
        ask: Some(Arc::clone(&gate.hook)),
        launch_wait: Some(SHORT),
        ..OpenHooks::default()
    }
}

fn prompt() -> OpenHooks {
    OpenHooks {
        launch_wait: Some(NEVER),
        ..OpenHooks::default()
    }
}

fn last_vault(state: &AppState) -> Option<PathBuf> {
    state.lock_settings().last_vault.as_ref().map(PathBuf::from)
}

fn shown(path: &Path) -> Option<String> {
    Some(path.display().to_string())
}

#[test]
fn a_folder_that_answers_in_time_is_the_windows_vault() {
    let dir = folder("prompt");
    for boot in [
        Boot::default(),
        Boot {
            vault: Some(dir.to_path_buf()),
            open: Some("a.md".to_owned()),
            ..Boot::default()
        },
    ] {
        let (state, seen) = build(Some(&dir), boot, prompt());
        let launch = launch(&state, &seen);
        assert_eq!(launch.opened.expect("opened").vault_id, "v1");
        assert_eq!(launch.opening, None);
        assert_eq!(launch.vault_left, None);
        assert_eq!(seen.opened.load(Ordering::SeqCst), 0);
        state.close_vault();
    }
}

#[test]
fn with_nothing_to_open_there_is_nothing_to_wait_for() {
    let (state, seen) = build(None, Boot::default(), prompt());
    let launch = launch(&state, &seen);
    assert!(launch.opened.is_none());
    assert_eq!(launch.opening, None);
    assert_eq!(state.launch_result(), LaunchEnd::Overtaken);
}

#[test]
fn a_held_folder_leaves_the_window_to_go_ahead_and_arrives_afterwards() {
    let dir = folder("held");
    let gate = gate(&dir);
    let (state, seen) = build(Some(&dir), Boot::default(), held_ask(&gate));
    state
        .lock_settings()
        .remember_open(&dir.canonicalize().expect("root"), "a.md");
    let launch = launch(&state, &seen);
    assert!(launch.opened.is_none());
    assert_eq!(launch.opening, shown(&dir));
    assert_eq!(launch.vault_left, None);
    assert_eq!(state.vault_id(), None);

    gate.release.send(()).expect("release");
    assert_eq!(
        state.launch_result(),
        LaunchEnd::Opened {
            vault_id: "v1".to_owned(),
            open: Some("a.md".to_owned()),
        }
    );
    assert_eq!(seen.opened.load(Ordering::SeqCst), 1);
    state.close_vault();
}

/// `--open` names a note, but a window that went ahead without the vault cannot read it:
/// `BootInfo` then has no note, and `launch_result` names it (`--vault` held, and the
/// remembered vault that arrives after the wait).
#[test]
fn a_window_without_its_vault_is_named_no_note() {
    let dir = folder("held-note");
    for explicit in [true, false] {
        let boot = Boot {
            vault: explicit.then(|| dir.to_path_buf()),
            open: Some("a.md".to_owned()),
            ..Boot::default()
        };
        let gate = gate(&dir);
        let (state, seen) = build(Some(&dir), boot, held_ask(&gate));
        let late = launch(&state, &seen);
        assert_eq!(late.opening, shown(&dir));
        assert_eq!(late.note, None, "--vault {explicit}");
        gate.release.send(()).expect("release");
        assert_eq!(
            state.launch_result(),
            LaunchEnd::Opened {
                vault_id: "v1".to_owned(),
                open: Some("a.md".to_owned()),
            }
        );
        state.close_vault();
    }

    // In time, the note is `BootInfo`'s, as before.
    let boot = Boot {
        open: Some("a.md".to_owned()),
        ..Boot::default()
    };
    let (state, seen) = build(Some(&dir), boot, prompt());
    assert_eq!(launch(&state, &seen).note, Some("a.md".to_owned()));
    state.close_vault();
}

#[test]
fn a_launch_with_no_thread_opens_on_the_callers() {
    let dir = folder("no-thread");
    let (state, seen) = build(
        Some(&dir),
        Boot::default(),
        OpenHooks {
            no_launch_thread: true,
            ..prompt()
        },
    );
    assert!(launch(&state, &seen).opened.is_some());
    state.close_vault();
}

#[test]
fn a_launch_that_panics_has_failed() {
    let dir = folder("panic");
    let (state, seen) = build(
        Some(&dir),
        Boot::default(),
        OpenHooks {
            ask: Some(Arc::new(|_: &Path| panic!("injected"))),
            ..prompt()
        },
    );
    assert_eq!(launch(&state, &seen).opening, shown(&dir));
    assert!(matches!(
        state.launch_result(),
        LaunchEnd::Failed { vault_id: None, .. }
    ));
}

#[test]
fn a_folder_that_is_left_is_named_in_time_and_told_late() {
    let dir = folder("left");
    let empty = dir.join("empty");
    std::fs::create_dir(&empty).expect("empty");

    let (state, seen) = build(Some(&empty), Boot::default(), prompt());
    let in_time = launch(&state, &seen);
    assert_eq!(in_time.vault_left, shown(&empty));
    assert_eq!(in_time.opening, None);

    let gate = gate(&empty);
    let hook = Arc::clone(&gate.hook);
    let (state, seen) = build(
        Some(&empty),
        Boot::default(),
        OpenHooks {
            look: Some(Arc::new(move |path: &Path| {
                hook(path);
                Ok(None)
            })),
            launch_wait: Some(SHORT),
            ..OpenHooks::default()
        },
    );
    let late = launch(&state, &seen);
    assert_eq!(late.vault_left, None);
    assert_eq!(late.opening, shown(&empty));
    gate.release.send(()).expect("release");
    assert_eq!(state.launch_result(), LaunchEnd::Left);
    assert_eq!(std::fs::read_dir(&empty).expect("list").count(), 0);
}

#[test]
fn a_failed_open_is_told_with_its_error_in_time_and_late() {
    let dir = folder("failed");
    let missing = dir.join("no-such-vault");
    let boot = || Boot {
        vault: Some(missing.clone()),
        ..Boot::default()
    };
    let not_found = LaunchEnd::Failed {
        vault_id: None,
        error: IpcError::VaultNotFound {
            path: missing.display().to_string(),
        },
    };

    // `--vault`, in time: a folder that is not there is a failure, not a left one.
    let (state, seen) = build(None, boot(), prompt());
    let in_time = launch(&state, &seen);
    assert_eq!(in_time.opening, shown(&missing));
    assert_eq!(in_time.vault_left, None);
    assert_eq!(state.launch_result(), not_found);

    // `--vault`, late.
    let held = gate(&missing);
    let (state, seen) = build(None, boot(), held_ask(&held));
    assert_eq!(launch(&state, &seen).opening, shown(&missing));
    held.release.send(()).expect("release");
    assert_eq!(state.launch_result(), not_found);

    // The remembered vault, after it was announced: in time, then late.
    for late in [false, true] {
        let held = gate(&dir);
        let mut hooks = if late { held_ask(&held) } else { prompt() };
        hooks.fail_at = Some(FailAt::VaultThread);
        let (state, seen) = build(Some(&dir), Boot::default(), hooks);
        assert_eq!(launch(&state, &seen).opening, shown(&dir));
        if late {
            held.release.send(()).expect("release");
        }
        assert!(matches!(
            state.launch_result(),
            LaunchEnd::Failed { vault_id: Some(id), .. } if id == "v1"
        ));
    }
}

#[test]
fn a_pick_while_the_folder_is_held_overtakes_the_launch() {
    for same in [false, true] {
        let dir = folder(if same { "pick-same" } else { "pick-held" });
        let other = folder(if same { "pick-same-2" } else { "pick-other" });
        let gate = gate(&dir);
        let (state, seen) = build(Some(&dir), Boot::default(), held_ask(&gate));
        launch(&state, &seen);
        gate.entered.recv().expect("the launch is asking");

        // Asked before the pick, so that it is the pick that wakes it.
        let waiting = Arc::clone(&state);
        let asked = std::thread::spawn(move || waiting.launch_result());
        let picked = if same { &dir } else { &other };
        let (picking, path) = (Arc::clone(&state), picked.to_path_buf());
        let opened = unheld(move || picking.choose_vault_with(|| Some(path)))
            .expect("pick")
            .expect("opened");
        assert_eq!(
            unheld(move || asked.join().expect("answered")),
            LaunchEnd::Overtaken
        );
        assert_eq!(seen.opened.load(Ordering::SeqCst), 1);

        gate.release.send(()).expect("release");
        state.wait_for_launch_end();
        assert_eq!(seen.opened.load(Ordering::SeqCst), 1, "same {same}");
        assert_eq!(state.vault_id(), Some(opened.vault_id));
        assert_eq!(
            last_vault(&state),
            Some(picked.canonicalize().expect("root"))
        );
        assert_eq!(state.launch_result(), LaunchEnd::Overtaken);
        state.close_vault();
    }
}

#[test]
fn a_pick_after_the_launch_open_is_a_switch_and_the_answer_is_then_out_of_date() {
    let dir = folder("switch");
    let other = folder("switch-to");
    let (state, seen) = build(Some(&dir), Boot::default(), prompt());
    launch(&state, &seen);
    assert!(matches!(state.launch_result(), LaunchEnd::Opened { .. }));
    let opened = state
        .choose_vault_with(|| Some(other.to_path_buf()))
        .expect("pick")
        .expect("opened");
    assert_eq!(opened.vault_id, "v2");
    assert_eq!(state.launch_result(), LaunchEnd::Overtaken);
    state.close_vault();
}

#[test]
fn a_close_while_a_folder_is_held_goes_through_and_nothing_is_written_after_it() {
    for picked in [false, true] {
        let dir = folder(if picked { "close-pick" } else { "close-launch" });
        let gate = gate(&dir);
        let mut hooks = held_ask(&gate);
        hooks.launch_wait = Some(SHORT);
        let remembered = (!picked).then_some(&*dir);
        let (state, seen) = build(remembered.map(|dir| &**dir), Boot::default(), hooks);
        launch(&state, &seen);

        let pick = picked.then(|| {
            let (state, dir) = (Arc::clone(&state), dir.to_path_buf());
            std::thread::spawn(move || state.choose_vault_with(|| Some(dir)))
        });
        gate.entered.recv().expect("asking");

        let (destroyed, closed) = channel();
        assert!(crate::on_close_requested(&state, move || {
            let _ = destroyed.send(());
        }));
        unheld(move || closed.recv().expect("the window closes"));
        let asking = Arc::clone(&state);
        assert_eq!(unheld(move || asking.launch_result()), LaunchEnd::Overtaken);

        gate.release.send(()).expect("release");
        match pick {
            Some(pick) => assert!(pick.join().expect("pick").expect("cancel").is_none()),
            None => state.wait_for_launch_end(),
        }
        assert_eq!(state.vault_id(), None);
        assert_eq!(seen.opened.load(Ordering::SeqCst), 0);
        assert!(!dir.join(".serat").exists());
        assert_eq!(
            last_vault(&state),
            (!picked).then(|| dir.to_path_buf()),
            "unchanged"
        );
    }
}

#[test]
fn a_benchmark_run_waits_past_the_limit() {
    for boot in [
        Boot {
            exit_after_ready: true,
            ..Boot::default()
        },
        Boot {
            exit_after_walk: true,
            ..Boot::default()
        },
    ] {
        let dir = folder("benchmark");
        let gate = gate(&dir);
        let boot = Boot {
            vault: Some(dir.to_path_buf()),
            ..boot
        };
        // A limit of nothing, which a benchmark run does not take.
        let mut hooks = held_ask(&gate);
        hooks.launch_wait = Some(Duration::ZERO);
        let (state, seen) = build(None, boot, hooks);
        let release = gate.release.clone();
        let entered = gate.entered;
        let releasing = std::thread::spawn(move || {
            entered.recv().expect("asking");
            release.send(()).expect("release");
        });
        let launch = launch(&state, &seen);
        assert!(launch.opened.is_some());
        assert_eq!(launch.opening, None);
        releasing.join().expect("released");
        state.close_vault();
    }
}

#[test]
fn a_held_history_file_holds_up_neither_the_open_nor_a_switch_nor_the_close() {
    let dir = folder("record");
    let other = folder("record-other");
    let gate = gate(&dir);
    let (state, seen) = build(
        Some(&dir),
        Boot::default(),
        OpenHooks {
            record_load: Some((Arc::clone(&gate.hook), SHORT)),
            ..prompt()
        },
    );
    assert!(launch(&state, &seen).opened.is_some());
    gate.entered.recv().expect("the load is held");
    let switcher = Arc::clone(&state.open_lock().as_ref().expect("open").switcher);
    let answer = switcher.query(&crate::ipc::SwitcherQueryArgs {
        query: String::new(),
        limit: 5,
        seq: 1,
    });
    assert!(!answer.discarded);
    drop(switcher);
    state
        .choose_vault_with(|| Some(other.to_path_buf()))
        .expect("switch")
        .expect("opened");
    state.close_vault();
    gate.release.send(()).expect("release");
}
