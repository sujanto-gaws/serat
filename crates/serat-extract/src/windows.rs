//! The worker on Windows (task #258; NFR-SEC-03, FR-BIN-07, NFR-REL-03). A process
//! cannot confine itself this way, so the parent creates it confined:
//!
//! - **An AppContainer with no capabilities.** No network, and no file, registry key or
//!   object but those that grant this container or `ALL APPLICATION PACKAGES`
//!   (<https://learn.microsoft.com/windows/win32/secauthz/appcontainer-isolation>).
//! - **A job object the process is created inside** (`PROC_THREAD_ATTRIBUTE_JOB_LIST`):
//!   one active process, so it starts no other; a commit limit; and it dies when the
//!   job's handle closes, the app's death included
//!   (<https://learn.microsoft.com/windows/win32/api/winnt/ns-winnt-jobobject_basic_limit_information>).
//! - **A handle list** with its three standard handles and nothing else, and no
//!   console (`DETACHED_PROCESS`), so no window.
//!
//! It is created suspended and resumed only once its token says it is in a container
//! with no network capability. Anything that fails on the way refuses the worker.
//!
//! The wall clock is the caller's: dropping [`Worker`] kills it. The Win32 calls are
//! `win-custody`'s, because the workspace forbids `unsafe`.

use std::fs::File;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use win_custody::{
    AppContainerAccess, AppContainerProfile, Job, JobLimits, Launch, ObjectSecurityDescriptor,
    OwnedSid, Process, SecurityDescriptor, anonymous_pipe, current_user_sid_string,
};
use windows_service::service::{ServiceAccess, ServiceState};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

use super::{Exit, Refused};
use crate::contract::Limits;

/// ADR-0024 Amendment 9 is proposed, so a build has no workers on Windows unless the
/// hosted tests or the desktop check ask for them. Off, nothing is started or made.
pub(super) const SUPPORTED: bool = cfg!(feature = "windows-workers");

/// Why, while not [`SUPPORTED`].
pub(super) const UNSUPPORTED: &str =
    "This version of Serat does not read documents on Windows yet.";

#[cfg(all(feature = "windows-workers", not(debug_assertions)))]
compile_error!("windows-workers is for tests and the desktop check, never a release build");

pub(super) type Input = File;
pub(super) type Output = File;

/// The container's name, and so of its folder under `%LOCALAPPDATA%\Packages`. The
/// crate's own tests have their own, and leave the installed app's alone.
const PROFILE: &str = if cfg!(test) {
    "serat.extraction.test"
} else {
    "serat.extraction"
};

/// `FILE_GENERIC_READ | FILE_GENERIC_EXECUTE`: all the container has in its folder.
const READ_EXECUTE: u32 = 0x0012_00a9;

/// `FILE_ATTRIBUTE_REPARSE_POINT` and `SE_DACL_PROTECTED`.
const REPARSE_POINT: u32 = 0x400;
const DACL_PROTECTED: u16 = 0x1000;

/// The errors of a machine short of a resource for the moment (`ERROR_NOT_ENOUGH_MEMORY`,
/// `OUTOFMEMORY`, `NO_SYSTEM_RESOURCES`, `WORKING_SET_QUOTA`, `COMMITMENT_LIMIT`,
/// `NOT_ENOUGH_QUOTA`). Every other failure to start a confined worker means this machine
/// will not have one.
const SHORTAGES: [i32; 6] = [8, 14, 1450, 1453, 1455, 1816];

/// Process creation flags
/// (<https://learn.microsoft.com/windows/win32/procthread/process-creation-flags>).
const DETACHED_PROCESS: u32 = 0x0000_0008;
const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;

/// The capabilities that would give a container a network.
const NETWORK: [&str; 3] = [
    "internetClient",
    "internetClientServer",
    "privateNetworkClientServer",
];

/// All the worker is given of the app's environment. Creating a process in a container
/// with a block that lacks these fails (error 203), and Windows points `LOCALAPPDATA`
/// at the container's own folder.
const ENVIRONMENT: [&str; 2] = ["SystemRoot", "LOCALAPPDATA"];

/// How long a killed worker is waited for.
const REAP: Duration = Duration::from_secs(5);

/// The services that run while a container's network block is what was measured, and
/// what each is called to the user (ADR-0024 Amendment 9 section 5). The block was not
/// measured without them, so without them no worker is started.
const SERVICES: [(&str, &str); 2] = [
    ("mpssvc", "Windows Defender Firewall service (mpssvc)"),
    ("BFE", "Base Filtering Engine service (BFE)"),
];

/// Whether the named service is running: [`is_running`], or a test's answer.
type IsRunning = fn(&str) -> io::Result<bool>;

/// Asked with the right to connect and to query a state, which needs no elevation.
fn is_running(name: &str) -> io::Result<bool> {
    let of = |e: windows_service::Error| match e {
        windows_service::Error::Winapi(e) => e,
        other => io::Error::other(other),
    };
    let manager =
        ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT).map_err(of)?;
    let service = manager
        .open_service(name, ServiceAccess::QUERY_STATUS)
        .map_err(of)?;
    let status = service.query_status().map_err(of)?;
    Ok(status.current_state == ServiceState::Running)
}

/// An error whose text is the reason shown, unless both [`SERVICES`] answer that they
/// run. A service that is missing, or cannot be asked, does not.
fn require_services(running: IsRunning) -> io::Result<()> {
    for (name, called) in SERVICES {
        let answer = running(name);
        if !matches!(answer, Ok(true)) {
            eprintln!("serat-extract: service {name}: {answer:?}");
            return Err(io::Error::other(format!(
                "The {called} is not running. Serat needs it to keep a document's reader \
                 off the network. Start it and open the vault again."
            )));
        }
    }
    Ok(())
}

/// The container every worker of one extractor is created in.
#[derive(Debug)]
pub(crate) struct Spawner {
    running: IsRunning,
    /// Set up on first use, and again after a failure.
    container: Mutex<Option<Arc<AppContainerProfile>>>,
}

pub(super) struct Started {
    pub worker: Worker,
    pub stdin: Input,
    pub stdout: Output,
}

impl Spawner {
    pub(crate) fn new() -> io::Result<Self> {
        Ok(Self {
            running: is_running,
            container: Mutex::new(None),
        })
    }

    fn container(&self) -> io::Result<Arc<AppContainerProfile>> {
        let mut made = self
            .container
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(container) = &*made {
            return Ok(Arc::clone(container));
        }
        let container = Arc::new(open_container()?);
        *made = Some(Arc::clone(&container));
        Ok(container)
    }

    pub(super) fn start(&self, worker: &Path, limits: &Limits) -> Result<Started, Refused> {
        if !worker.is_file() {
            return Err(Refused::Missing);
        }
        self.launch(worker, &[], limits.memory_bytes)
            .map_err(|(step, e)| {
                // No vault content is in it, and the reason shown leaves the path out.
                eprintln!(
                    "serat-extract: no confined worker ({step}): {e} [{}]",
                    worker.display()
                );
                if step == "service" {
                    // It names what to start, so no step goes before it.
                    Refused::Unconfinable(e.to_string())
                } else if step == "create"
                    && e.kind() == io::ErrorKind::NotFound
                    && !worker.is_file()
                {
                    Refused::Missing
                } else if is_shortage(&e) {
                    Refused::Io
                } else {
                    Refused::Unconfinable(format!("{step}: {e}"))
                }
            })
    }

    /// Every failure names its step.
    fn launch(
        &self,
        worker: &Path,
        args: &[&str],
        memory_bytes: u64,
    ) -> Result<Started, (&'static str, io::Error)> {
        let at = |step: &'static str| move |e: io::Error| (step, e);
        // First, so that no later step's error hides the reason, and before anything is
        // made or started. Before each worker: a session can last for days.
        require_services(self.running).map_err(at("service"))?;
        let container = self.container().map_err(at("container"))?;
        // A container reads nothing it is not granted, its own image included. Under
        // Program Files it already may, and nothing is written. Elsewhere the rule
        // goes on this one file of the app's installation, never on a folder.
        container
            .ensure_path_access(worker, AppContainerAccess::ReadExecute)
            .map_err(at("grant"))?;
        let limits = JobLimits::new()
            .kill_on_close(true)
            .die_on_unhandled_exception(true)
            .active_processes(1)
            .process_memory(usize::try_from(memory_bytes).unwrap_or(usize::MAX));
        let job = Job::create(&limits).map_err(at("job"))?;
        let (child_in, stdin) = anonymous_pipe().map_err(at("pipe"))?;
        let (stdout, child_out) = anonymous_pipe().map_err(at("pipe"))?;

        let system = system_directory().map_err(at("environment"))?;
        let mut launch = Launch::new(worker);
        launch.args(args).env_clear();
        for name in ENVIRONMENT {
            if let Some(value) = std::env::var_os(name) {
                launch.env(name, value);
            }
        }
        // Not inside the vault (contract rule 5), and readable by a container. stderr
        // is left unset, which is `NUL`.
        launch
            .current_dir(system)
            .stdin(&child_in)
            .stdout(&child_out)
            .create_no_window(false)
            .creation_flags(DETACHED_PROCESS | BELOW_NORMAL_PRIORITY_CLASS)
            .app_container(&container);
        let child = launch.spawn_suspended_in_job(&job).map_err(at("create"))?;
        // Nothing of it has run. Dropping it here kills it.
        verify(child.process()).map_err(at("verify"))?;
        let process = child.resume().map_err(at("resume"))?;
        Ok(Started {
            worker: Worker {
                process,
                job: Some(job),
            },
            stdin: File::from(stdin),
            stdout: File::from(stdout),
        })
    }
}

fn verify(process: &Process) -> io::Result<()> {
    if !process.is_app_container()? {
        return Err(io::Error::other("the worker is not in an AppContainer"));
    }
    for capability in NETWORK {
        if process.has_capability(capability)? {
            return Err(io::Error::other("the worker has a network capability"));
        }
    }
    Ok(())
}

fn system_directory() -> io::Result<PathBuf> {
    std::env::var_os("SystemRoot")
        .map(|root| Path::new(&root).join("System32"))
        .ok_or_else(|| io::Error::other("SystemRoot is not set"))
}

fn is_shortage(error: &io::Error) -> bool {
    error
        .raw_os_error()
        .is_some_and(|code| SHORTAGES.contains(&code))
}

fn create_profile() -> io::Result<AppContainerProfile> {
    AppContainerProfile::create_or_open(
        PROFILE,
        "Serat extraction",
        "Reads documents with no network and no files",
    )
}

fn package_folder() -> io::Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| io::Error::other("LOCALAPPDATA is not set"))?;
    Ok(Path::new(&local).join("Packages").join(PROFILE))
}

/// Windows gives a container a folder of its own that it may write to. A worker writes
/// no file (contract rule 3), so the container is left only read and execute there.
/// The folder is Serat's: it was made by creating the container.
fn open_container() -> io::Result<AppContainerProfile> {
    let mut container = create_profile()?;
    let folder = package_folder()?;
    // A profile whose folder was deleted. Made once more, and refused if there is still
    // nothing to close: a worker never runs with a folder nobody looked at.
    if !folder.try_exists()? {
        container.delete()?;
        container = create_profile()?;
        if !folder.try_exists()? {
            return Err(io::Error::other("the container has no folder to close"));
        }
    }
    close_folder(&folder, &container.sid_string()?)?;
    Ok(container)
}

/// Leave `package` read and execute in the tree under `folder`, writing the rules only
/// where they are not already so. Says whether it wrote.
fn close_folder(folder: &Path, package: &str) -> io::Result<bool> {
    let user = current_user_sid_string()?;
    // The user, SYSTEM and Administrators keep full control.
    let owners = [user.as_str(), "S-1-5-18", "S-1-5-32-544"]
        .map(OwnedSid::from_string)
        .into_iter()
        .collect::<io::Result<Vec<_>>>()?;
    let container = OwnedSid::from_string(package)?;
    let entries = tree(folder)?;
    let closed = || -> io::Result<bool> {
        if ObjectSecurityDescriptor::query_file(folder)?.control()? & DACL_PROTECTED == 0 {
            return Ok(false);
        }
        for entry in &entries {
            if !is_closed(entry, &owners, &container)? {
                return Ok(false);
            }
        }
        Ok(true)
    };
    if closed()? {
        return Ok(false);
    }
    let rules = format!(
        "D:P(A;OICI;FA;;;{user})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;{READ_EXECUTE:#x};;;{package})"
    );
    SecurityDescriptor::from_sddl(&rules)?.apply_to_tree(folder, true)?;
    if closed()? {
        Ok(true)
    } else {
        Err(io::Error::other("the container's folder stayed writable"))
    }
}

/// `root` and everything under it. A link or junction anywhere is refused: the rules
/// written here must not reach, nor be read from, a file somewhere else.
fn tree(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut all = vec![root.to_owned()];
    let mut next = 0;
    while let Some(path) = all.get(next).cloned() {
        next += 1;
        let meta = std::fs::symlink_metadata(&path)?;
        if meta.file_attributes() & REPARSE_POINT != 0 {
            let inside = path.strip_prefix(root).unwrap_or(&path).display();
            return Err(io::Error::other(format!(
                "a link in the container's folder: {inside}"
            )));
        }
        if meta.is_dir() {
            for entry in std::fs::read_dir(&path)? {
                all.push(entry?.path());
            }
        }
    }
    Ok(all)
}

/// Whether `container` has no more than read and execute on `path`, and nobody but it and
/// `owners` is named there.
fn is_closed(path: &Path, owners: &[OwnedSid], container: &OwnedSid) -> io::Result<bool> {
    let Ok(dacl) = ObjectSecurityDescriptor::query_file(path)?.dacl() else {
        return Ok(false);
    };
    let mut named = false;
    for ace in dacl.allowed_aces() {
        if ace.trustee_matches(container) {
            named = true;
            if ace.mask() & !READ_EXECUTE != 0 {
                return Ok(false);
            }
        } else if !owners.iter().any(|owner| ace.trustee_matches(owner)) {
            return Ok(false);
        }
    }
    Ok(named)
}

/// Kills and reaps the worker on every way out.
pub(super) struct Worker {
    process: Process,
    job: Option<Job>,
}

impl Worker {
    pub(super) fn try_exit(&mut self) -> io::Result<Option<Exit>> {
        // A container refuses with an error and kills nothing, so no exit is the
        // sandbox's own.
        Ok(self.process.exit_code()?.map(|code| Exit {
            code: Some(code.cast_signed()),
            by_sandbox: false,
        }))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            let _ = job.terminate(1);
        }
        let _ = self.process.wait(Some(REAP));
    }
}

#[cfg(all(test, feature = "windows-workers"))]
#[path = "windows_tests.rs"]
mod tests;
