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
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use win_custody::{
    AppContainerAccess, AppContainerProfile, Job, JobLimits, Launch, Process, SecurityDescriptor,
    anonymous_pipe, current_user_sid_string,
};

use super::{Exit, Refused};
use crate::contract::Limits;

pub(super) const SUPPORTED: bool = true;

pub(super) type Input = File;
pub(super) type Output = File;

/// The container's name, and so of its folder under `%LOCALAPPDATA%\Packages`.
const PROFILE: &str = "serat.extraction";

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

/// The container every worker of one extractor is created in.
#[derive(Debug)]
pub(crate) struct Spawner {
    /// Set up on first use. A failure stands for the session, which the extractor
    /// turns off anyway.
    container: OnceLock<Result<AppContainerProfile, String>>,
}

pub(super) struct Started {
    pub worker: Worker,
    pub stdin: Input,
    pub stdout: Output,
}

impl Spawner {
    pub(crate) fn new() -> io::Result<Self> {
        Ok(Self {
            container: OnceLock::new(),
        })
    }

    fn container(&self) -> io::Result<&AppContainerProfile> {
        self.container
            .get_or_init(|| open_container().map_err(|e| e.to_string()))
            .as_ref()
            .map_err(|e| io::Error::other(e.clone()))
    }

    pub(super) fn start(&self, worker: &Path, limits: &Limits) -> Result<Started, Refused> {
        if !worker.is_file() {
            return Err(Refused::Missing);
        }
        self.launch(worker, &[], limits.memory_bytes)
            .map_err(|(step, e)| {
                // The one trace of why extraction is off. No vault content is in it.
                eprintln!(
                    "serat-extract: no confined worker ({step}): {e} [{}]",
                    worker.display()
                );
                // Every step before the last is part of the confinement itself. Of
                // `CreateProcess`'s own errors, these say it will not do it here.
                let confinement = step != "create"
                    || matches!(
                        e.kind(),
                        io::ErrorKind::PermissionDenied
                            | io::ErrorKind::Unsupported
                            | io::ErrorKind::InvalidInput
                    )
                    // ERROR_ENVVAR_NOT_FOUND.
                    || e.raw_os_error() == Some(203);
                if confinement {
                    Refused::Unconfinable
                } else {
                    Refused::Io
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
            .app_container(container);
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

fn open_container() -> io::Result<AppContainerProfile> {
    let container = AppContainerProfile::create_or_open(
        PROFILE,
        "Serat extraction",
        "Reads documents with no network and no files",
    )?;
    make_folder_read_only(&container)?;
    Ok(container)
}

/// Windows gives a container a folder of its own that it may write to. A worker writes
/// no file (contract rule 3), so the container is left only read and execute there.
/// The folder is Serat's: it was made by creating the container above.
fn make_folder_read_only(container: &AppContainerProfile) -> io::Result<()> {
    let local = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| io::Error::other("LOCALAPPDATA is not set"))?;
    let folder = Path::new(&local).join("Packages").join(PROFILE);
    if !folder.try_exists()? {
        return Ok(());
    }
    let user = current_user_sid_string()?;
    let package = container.sid_string()?;
    // Full control for the user, SYSTEM and Administrators; 0x1200a9 is
    // FILE_GENERIC_READ | FILE_GENERIC_EXECUTE.
    let rules = format!(
        "D:P(A;OICI;FA;;;{user})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;{package})"
    );
    SecurityDescriptor::from_sddl(&rules)?.apply_to_tree(&folder, true)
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

#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;
