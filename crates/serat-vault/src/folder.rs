//! Is the folder at the vault's path still the vault's folder (task #399; NFR-REL-01,
//! FR-VLT-04; architecture §3.4, *When the vault folder goes away while the vault is
//! open*, rules 1 and 4)?
//!
//! A drive that goes leaves no folder, an empty mount point, or somebody else's. A
//! write there would be answered as saved and be out of sight once the drive is back.
//! So every write asks before it reads or creates anything, and again directly before
//! its rename.
//!
//! There are two proofs: the [`FileIdentity`] from the opening, which costs one stat,
//! and the session token, an empty file `.serat/session-<32 hex digits>` that a thread
//! of its own writes. The token only ever adds a yes: it is for a drive that returns
//! under another device number.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serat_core::{FolderProblem, VaultError};

use crate::{FileIdentity, Vault, atomic};

const SERAT_DIR: &str = ".serat";
const PREFIX: &str = "session-";
/// The least time between two attempts at the token.
const RETRY_AFTER: Duration = Duration::from_secs(30);
/// A token file this old is left by a session that did not close.
const STALE_AFTER: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// What the checks of one vault have learnt, shared by its clones.
#[derive(Debug, Default)]
pub(crate) struct Proofs {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Debug, Default)]
struct State {
    /// Another identity that was seen to hold the token, and counts since.
    accepted: Option<FileIdentity>,
    /// The name of the last token that was written.
    token: Option<String>,
    /// An attempt failed in the right folder and none has succeeded since: there is
    /// only one proof, so Serat cannot tell and asks only for a folder.
    one_proof: bool,
    /// The identity of the folder the user accepted last, which then counts in place
    /// of the opening's.
    replaced: Option<Option<FileIdentity>>,
    /// How many folders the user has accepted: what began before the last one counts
    /// for nothing.
    acceptances: u32,
    /// `.serat/` has been seen in the folder in this session: an absence in a folder
    /// without it is then no witness (architecture §3.4).
    had_serat: bool,
    /// A save went through since the token's thread last looked.
    saved: bool,
    /// The look for `.serat/` fails: nothing on Linux makes it, for root.
    #[cfg(test)]
    look_fails: bool,
}

impl Proofs {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A write went through: the token's thread may have something to repair. It is
    /// woken only when it has nothing of the kind to do yet, so that a save makes no
    /// system call here (NFR-PRF-03).
    pub(crate) fn saved(&self) {
        let told = std::mem::replace(&mut self.lock().saved, true);
        if !told {
            self.changed.notify_all();
        }
    }
}

/// What a folder was recognised by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum By {
    /// The identity or the token.
    Proof,
    /// Being a folder, which is all there is to ask with one proof or none.
    FolderAlone,
}

/// Whether the session token is in the folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenLook {
    /// The file this session wrote is there.
    Found,
    /// A session that never wrote one has none to find.
    NotFound,
    /// The look ended in another error, which says neither.
    CouldNotLook,
}

/// What [`Vault::ask_folder`] saw, all in one look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderAnswer {
    /// The check's no, or `None`: the folder may be taken for the vault's.
    pub problem: Option<FolderProblem>,
    /// The identity it saw, or `None` if there is none to be had.
    pub identity: Option<FileIdentity>,
    /// The token this session wrote last, looked for whatever the identity.
    pub token: TokenLook,
}

/// Whether a lookup says that nothing is at the path. For a path under a file Linux
/// answers `NotADirectory` and Windows `NotFound`, so the two are one answer.
pub(crate) fn not_there(err: &io::Error) -> bool {
    matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

/// Create `dir` and what is missing above it, **below `root` only**.
pub(crate) fn create_below(root: &Path, dir: &Path) -> io::Result<()> {
    if dir == root {
        return Ok(());
    }
    match fs::create_dir(dir) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => {
            let parent = dir.parent().ok_or(err)?;
            create_below(root, parent)?;
            match fs::create_dir(dir) {
                Err(err) if !dir.is_dir() => Err(err),
                _ => Ok(()),
            }
        }
        Err(_) if dir.is_dir() => Ok(()),
        Err(err) => Err(err),
    }
}

/// Have `.serat/` at `dir`: a real folder, not a link. Another thread making it at the
/// same moment is a success (#405): at the first open of a vault the index lock does.
/// `true` if this call made it.
pub(crate) fn serat_dir(dir: &Path) -> io::Result<bool> {
    serat_dir_with(dir, || {})
}

/// [`serat_dir`] with a hook between the look and the creation, which is where the
/// other thread gets in.
pub(crate) fn serat_dir_with(dir: &Path, between: impl FnOnce()) -> io::Result<bool> {
    let real = |meta: fs::Metadata| {
        if meta.file_type().is_symlink() {
            Err(io::Error::other(".serat is a symbolic link"))
        } else if !meta.is_dir() {
            // Said here, so that no create under it is tried: its answer differs by
            // platform.
            Err(io::Error::new(
                ErrorKind::NotADirectory,
                ".serat is not a folder",
            ))
        } else {
            Ok(false)
        }
    };
    match fs::symlink_metadata(dir) {
        Ok(meta) => real(meta),
        Err(err) if err.kind() == ErrorKind::NotFound => {
            between();
            match fs::create_dir(dir) {
                Ok(()) => Ok(true),
                Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                    let meta = fs::symlink_metadata(dir)?;
                    if meta.is_dir() { real(meta) } else { Err(err) }
                }
                Err(err) => Err(err),
            }
        }
        Err(err) => Err(err),
    }
}

impl Vault {
    /// `Ok` if the folder at the root may be taken for the vault's. `label` names what
    /// was to be read or written.
    ///
    /// # Errors
    ///
    /// [`VaultError::VaultFolder`] if the folder is not there or is not recognised;
    /// [`VaultError::Io`] if it cannot be looked at, which says neither.
    pub fn check_folder(&self, label: &str) -> Result<(), VaultError> {
        self.recognised(label).map(drop)
    }

    fn recognised(&self, label: &str) -> Result<By, VaultError> {
        let no = |problem| VaultError::VaultFolder {
            path: label.to_owned(),
            problem,
        };
        match self.recognise_folder() {
            Ok(Some(by)) => Ok(by),
            Ok(None) => Err(no(FolderProblem::NotRecognised)),
            Err(err) if not_there(&err) => Err(no(FolderProblem::Missing)),
            Err(err) => Err(VaultError::Io {
                path: label.to_owned(),
                message: err.to_string(),
            }),
        }
    }

    /// The check before Serat says that something is not there (a "not found", the
    /// start and the end of a walk), and before anything makes `.serat/` or a folder
    /// under it. An empty mount point is a folder too, so where being a folder is all
    /// there is to ask, it must also hold `.serat/` if this vault has had one in this
    /// session (architecture §3.4, rule 1).
    ///
    /// # Errors
    ///
    /// As [`Vault::check_folder`], and [`VaultError::VaultFolder`] for a folder without
    /// the `.serat/` it has had. At any error, make nothing.
    pub fn check_folder_and_witness(&self, label: &str) -> Result<(), VaultError> {
        if self.recognised(label)? == By::Proof {
            return Ok(());
        }
        match self.unwitnessed(label, self.serat_there())? {
            Some(problem) => Err(VaultError::VaultFolder {
                path: label.to_owned(),
                problem,
            }),
            None => Ok(()),
        }
    }

    /// What is wrong with a folder that was recognised by being a folder, given the
    /// look for its `.serat/`.
    fn unwitnessed(
        &self,
        label: &str,
        there: io::Result<bool>,
    ) -> Result<Option<FolderProblem>, VaultError> {
        match there {
            Ok(true) => {
                self.proofs.lock().had_serat = true;
                Ok(None)
            }
            Ok(false) => Ok(self
                .proofs
                .lock()
                .had_serat
                .then_some(FolderProblem::NotRecognised)),
            Err(err) => Err(VaultError::Io {
                path: label.to_owned(),
                message: err.to_string(),
            }),
        }
    }

    /// Whether the folder holds `.serat/` as a real folder.
    fn serat_there(&self) -> io::Result<bool> {
        let looked = fs::symlink_metadata(self.root.join(SERAT_DIR));
        #[cfg(test)]
        let looked = if self.proofs.lock().look_fails {
            Err(ErrorKind::PermissionDenied.into())
        } else {
            looked
        };
        match looked {
            Ok(meta) => Ok(meta.is_dir()),
            Err(err) if not_there(&err) => Ok(false),
            Err(err) => Err(err),
        }
    }

    /// [`Vault::serat_there`], remembering that it was: for a folder that has just been
    /// recognised.
    pub(crate) fn look_for_serat(&self) -> io::Result<bool> {
        let found = self.serat_there()?;
        if found {
            self.proofs.lock().had_serat = true;
        }
        Ok(found)
    }

    /// The user says that the folder at the path is the vault (architecture §3.4,
    /// rule 6): the folder of identity `seen`, which they were shown, and no other. The
    /// vault then stands as after a fresh opening of it: that identity counts, also for
    /// [`Vault::identity`], the opening's, every later one and the old token count no
    /// more, and it has had no `.serat/` until a look finds one. Wake the token's
    /// thread afterwards.
    ///
    /// # Errors
    ///
    /// [`VaultError::VaultFolder`] if there is no folder or it is another one;
    /// [`VaultError::Io`] if it cannot be looked at. Nothing has changed then.
    pub fn accept_folder(&self, seen: Option<FileIdentity>) -> Result<(), VaultError> {
        self.accept_folder_with(seen, || {})
    }

    /// [`Vault::accept_folder`] with a hook between its two reads of the identity.
    pub(crate) fn accept_folder_with(
        &self,
        seen: Option<FileIdentity>,
        between: impl FnOnce(),
    ) -> Result<(), VaultError> {
        self.is_the_folder(seen)?;
        between();
        self.is_the_folder(seen)?;
        let mut state = self.proofs.lock();
        *state = State {
            replaced: Some(seen),
            acceptances: state.acceptances + 1,
            saved: state.saved,
            ..State::default()
        };
        Ok(())
    }

    /// A folder is at the path and its identity is `seen`.
    fn is_the_folder(&self, seen: Option<FileIdentity>) -> Result<(), VaultError> {
        let no = |problem| VaultError::VaultFolder {
            path: String::new(),
            problem,
        };
        let failed = |err: io::Error| VaultError::Io {
            path: String::new(),
            message: err.to_string(),
        };
        let is = match FileIdentity::look(&self.root) {
            Ok(is) => Some(is),
            Err(err) if not_there(&err) => return Err(no(FolderProblem::Missing)),
            // A folder that never has an identity to give is accepted without one.
            Err(_) if seen.is_none() && self.root.is_dir() => None,
            Err(err) => return Err(failed(err)),
        };
        if is == seen {
            Ok(())
        } else {
            Err(no(FolderProblem::NotRecognised))
        }
    }

    /// The identity that counts without a token: the opening's, or that of the folder
    /// the user has accepted since.
    pub(crate) fn opening(&self) -> Option<FileIdentity> {
        self.proofs.lock().replaced.unwrap_or(self.identity)
    }

    /// The check's table. `Ok(None)` is a folder with neither proof; an error is a
    /// folder that is missing or cannot be looked at.
    fn recognise_folder(&self) -> io::Result<Option<By>> {
        self.recognise_folder_with(|| {})
    }

    /// [`Vault::recognise_folder`] with a hook between the read of the identity and the
    /// look for the token.
    pub(crate) fn recognise_folder_with(&self, between: impl FnOnce()) -> io::Result<Option<By>> {
        if self.opening().is_none() {
            return if fs::metadata(&self.root)?.is_dir() {
                Ok(Some(By::FolderAlone))
            } else {
                Err(ErrorKind::NotFound.into())
            };
        }
        self.judge(FileIdentity::look(&self.root), || {
            between();
            self.look_for_token()
        })
    }

    /// The table over an identity that was read; `token` is asked only if the
    /// identity alone does not do.
    fn judge(
        &self,
        seen: io::Result<FileIdentity>,
        token: impl FnOnce() -> io::Result<bool>,
    ) -> io::Result<Option<By>> {
        if matches!(seen, Ok(seen) if Some(seen) == self.opening()) {
            return Ok(Some(By::Proof));
        }
        let (accepted, one_proof, acceptances) = {
            let state = self.proofs.lock();
            (state.accepted, state.one_proof, state.acceptances)
        };
        if matches!(seen, Ok(seen) if Some(seen) == accepted) {
            return Ok(Some(By::Proof));
        }
        if let Err(err) = &seen
            && not_there(err)
        {
            return Err(ErrorKind::NotFound.into());
        }
        let mut failed = None;
        match token() {
            Ok(true) => {
                // Read again: a drive that returned between the two looks has the
                // token, and `seen` is the identity of what stood in its place.
                if let Ok(seen) = seen
                    && matches!(FileIdentity::look(&self.root), Ok(now) if now == seen)
                {
                    let mut state = self.proofs.lock();
                    if state.acceptances == acceptances {
                        state.accepted = Some(seen);
                    }
                }
                return Ok(Some(By::Proof));
            }
            Ok(false) => {}
            Err(err) => failed = Some(err),
        }
        if one_proof && self.root.is_dir() {
            return Ok(Some(By::FolderAlone));
        }
        match (seen, failed) {
            (Err(err), _) | (_, Some(err)) => Err(err),
            _ => Ok(None),
        }
    }

    /// Whether the token this session wrote last is in the folder.
    fn look_for_token(&self) -> io::Result<bool> {
        // Taken out, so that no lock is held over a drive that may not answer.
        let token = self.proofs.lock().token.clone();
        let Some(name) = token else {
            return Ok(false);
        };
        match fs::symlink_metadata(self.token_path(&name)) {
            Ok(_) => Ok(true),
            Err(err) if not_there(&err) => Ok(false),
            Err(err) => Err(err),
        }
    }

    /// The check, the identity it saw and the token, for a folder that was lost
    /// (architecture §3.4, rule 4). The token is looked for also where the identity
    /// alone would do. It writes nothing and holds no lock while it looks, so a thread
    /// that hangs on a dead drive holds nothing else up.
    ///
    /// Two swaps within one look, away and back between the two reads of the identity,
    /// can still fool it. A drive that is pulled out and put back does not do that.
    ///
    /// # Errors
    ///
    /// [`VaultError::Io`] if nothing can be concluded: the folder could not be looked
    /// at, or it changed during the look.
    pub fn ask_folder(&self) -> Result<FolderAnswer, VaultError> {
        self.ask_folder_with(|_| {})
    }

    /// [`Vault::ask_folder`] with a hook after the look for the token, before the
    /// identity is read again.
    pub(crate) fn ask_folder_with(
        &self,
        hook: impl FnOnce(&mut io::Result<bool>),
    ) -> Result<FolderAnswer, VaultError> {
        let failed = |message: String| VaultError::Io {
            path: String::new(),
            message,
        };
        let missing = FolderAnswer {
            problem: Some(FolderProblem::Missing),
            identity: None,
            token: TokenLook::NotFound,
        };
        if self.opening().is_none() {
            // One proof at most: no token is written without an identity. One look
            // gives both answers; the check is asked only when it gives none.
            let identity = FileIdentity::look(&self.root).ok();
            let problem = match identity.map_or_else(|| self.check_folder(""), |_| Ok(())) {
                Ok(()) => self.unwitnessed("", self.serat_there())?,
                Err(VaultError::VaultFolder { problem, .. }) => Some(problem),
                Err(err) => return Err(err),
            };
            return Ok(FolderAnswer {
                problem,
                identity,
                token: TokenLook::NotFound,
            });
        }
        let before = match FileIdentity::look(&self.root) {
            Ok(before) => before,
            Err(err) if not_there(&err) => return Ok(missing),
            Err(err) => return Err(failed(err.to_string())),
        };
        let mut found = self.look_for_token();
        // Between the two reads too: both answers are of one folder.
        let serat = self.serat_there();
        hook(&mut found);
        let after = FileIdentity::look(&self.root).map_err(|err| failed(err.to_string()))?;
        if after != before {
            return Err(failed(
                "the folder changed while it was looked at".to_owned(),
            ));
        }
        let token = match found {
            Ok(true) => TokenLook::Found,
            Ok(false) => TokenLook::NotFound,
            Err(_) => TokenLook::CouldNotLook,
        };
        let problem = match self.judge(Ok(before), || found) {
            Ok(Some(By::Proof)) => {
                if matches!(serat, Ok(true)) {
                    self.proofs.lock().had_serat = true;
                }
                None
            }
            Ok(Some(By::FolderAlone)) => self.unwitnessed("", serat)?,
            Ok(None) => Some(FolderProblem::NotRecognised),
            Err(err) => return Err(failed(err.to_string())),
        };
        Ok(FolderAnswer {
            problem,
            identity: Some(before),
            token,
        })
    }

    /// The second check of a write, directly before its rename: at a no, the
    /// temporary file goes.
    pub(crate) fn check_before_rename(&self, label: &str, temp: &Path) -> Result<(), VaultError> {
        self.check_folder(label).inspect_err(|_| {
            let _ = fs::remove_file(temp);
        })
    }

    /// "Not found" is said only of the vault's own folder: a folder that has gone must
    /// not read as a deleted note. Costs nothing unless `result` is a `NotFound`.
    pub(crate) fn only_found_missing_here<T>(
        &self,
        result: Result<T, VaultError>,
    ) -> Result<T, VaultError> {
        if let Err(VaultError::NotFound { path }) = &result {
            self.check_folder_and_witness(path)?;
        }
        result
    }

    fn token_path(&self, name: &str) -> PathBuf {
        self.root.join(SERAT_DIR).join(name)
    }

    #[cfg(test)]
    pub(crate) fn with_a_failing_look_for_serat(&self) {
        self.proofs.lock().look_fails = true;
    }

    /// The state after an attempt at the token failed in the right folder.
    #[cfg(test)]
    pub(crate) fn with_one_proof(&self) {
        self.proofs.lock().one_proof = true;
    }

    /// Start the thread that writes the session token and writes it again if it is
    /// lost. Call it once a vault; dropping the answer ends the thread, which then
    /// removes its file. Nothing waits for it, so a dead drive holds nothing up.
    pub fn keep_folder_token(&self) -> TokenKeeper {
        self.keep_folder_token_with(RETRY_AFTER, |_| {})
    }

    pub(crate) fn keep_folder_token_with(
        &self,
        retry_after: Duration,
        hook: impl Fn(Step) + Send + 'static,
    ) -> TokenKeeper {
        let mut keeper = TokenKeeper {
            proofs: Arc::clone(&self.proofs),
            stop: Arc::default(),
            thread: None,
        };
        let stop = Arc::clone(&keeper.stop);
        let vault = self.clone();
        // In every vault: one opened without an identity can be given one when the
        // user accepts a folder, and then wants its token.
        let thread = std::thread::Builder::new()
            .name("serat-folder-token".to_owned())
            .spawn(move || vault.keep_token(&stop, retry_after, &hook));
        keeper.thread = thread.ok();
        keeper
    }

    fn keep_token(&self, stop: &Stop, retry_after: Duration, hook: &dyn Fn(Step)) {
        let mut last = Instant::now();
        // While no identity counts an attempt writes nothing, and nothing is cleaned
        // up either: there is nothing a token could be checked against.
        self.attempt_token(stop, hook);
        if self.opening().is_some() {
            self.remove_stale_tokens();
        }
        hook(Step::Waiting);
        loop {
            let mut state = self.proofs.lock();
            // A save inside the pause is remembered and looked at when it ends.
            loop {
                if stop.is_set() {
                    drop(state);
                    self.remove_token();
                    return;
                }
                let left = retry_after.saturating_sub(last.elapsed());
                state = if !state.saved {
                    self.proofs
                        .changed
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner)
                } else if !left.is_zero() {
                    self.proofs
                        .changed
                        .wait_timeout(state, left)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                } else {
                    break;
                };
            }
            state.saved = false;
            let token = state.token.clone();
            drop(state);
            // The pause runs from every look, not only from an attempt.
            last = Instant::now();
            let there =
                token.is_some_and(|name| fs::symlink_metadata(self.token_path(&name)).is_ok());
            if !there {
                self.attempt_token(stop, hook);
            }
            hook(Step::Waiting);
        }
    }

    /// Whether the folder's identity is one that counts.
    fn counts(&self, seen: &io::Result<FileIdentity>) -> Option<FileIdentity> {
        let seen = *seen.as_ref().ok()?;
        (Some(seen) == self.opening() || Some(seen) == self.proofs.lock().accepted).then_some(seen)
    }

    /// One attempt at a new token. It counts only if the folder had the identity
    /// before and after, and the file was seen on both sides of the second look.
    fn attempt_token(&self, stop: &Stop, hook: &dyn Fn(Step)) {
        let began = self.proofs.lock().acceptances;
        let Some(before) = self.counts(&FileIdentity::look(&self.root)) else {
            return;
        };
        // A new name each time: what a failed attempt left behind vouches for nothing.
        let name = format!("{PREFIX}{:016x}{:016x}", random(), random());
        let path = self.token_path(&name);
        let written = self.write_token(stop, hook, &path, began);
        // A write that failed in the right folder says something about the vault. A
        // file or a folder that is not where it was put says only that it moved.
        let cannot_write = written
            .as_ref()
            .is_err_and(|err| err.kind() != ErrorKind::NotFound);
        match written.and_then(|()| self.see_token(stop, hook, before, &path)) {
            Ok(()) => {
                let mut state = self.proofs.lock();
                // A folder was accepted meanwhile: this one was written for another.
                if state.acceptances == began {
                    state.token = Some(name);
                    state.one_proof = false;
                } else {
                    drop(state);
                    let _ = fs::remove_file(&path);
                }
            }
            Err(_) => {
                let _ = fs::remove_file(&path);
                if cannot_write
                    && !stop.is_set()
                    && self.counts(&FileIdentity::look(&self.root)).is_some()
                {
                    let mut state = self.proofs.lock();
                    state.one_proof |= state.acceptances == began;
                }
            }
        }
    }

    fn write_token(
        &self,
        stop: &Stop,
        hook: &dyn Fn(Step),
        path: &Path,
        began: u32,
    ) -> io::Result<()> {
        let dir = self.root.join(SERAT_DIR);
        stop.at(Step::Directory, hook)?;
        let made = serat_dir(&dir)?;
        let seen = FileIdentity::look(&self.root);
        if self.counts(&seen).is_some() {
            let mut state = self.proofs.lock();
            state.had_serat |= state.acceptances == began;
        } else if made && seen.is_ok() {
            // Another folder took its place: in an empty one this would stay as the
            // witness. Only an empty folder goes.
            let _ = fs::remove_dir(&dir);
            return Err(ErrorKind::NotFound.into());
        }
        stop.at(Step::File, hook)?;
        // Flushed, with its folders: a drive pulled out early is the case it is for.
        atomic::create_empty(path)?;
        atomic::sync_dir(&dir);
        if made {
            atomic::sync_dir(&self.root);
        }
        Ok(())
    }

    /// The file is there, the folder is the same, and the file is still there.
    fn see_token(
        &self,
        stop: &Stop,
        hook: &dyn Fn(Step),
        before: FileIdentity,
        path: &Path,
    ) -> io::Result<()> {
        stop.at(Step::Look, hook)?;
        fs::symlink_metadata(path)?;
        if FileIdentity::look(&self.root)? != before {
            return Err(io::Error::other("the folder changed"));
        }
        fs::symlink_metadata(path)?;
        stop.at(Step::Done, hook)
    }

    fn remove_token(&self) {
        let token = self.proofs.lock().token.clone();
        if let Some(name) = token
            && matches!(self.recognise_folder(), Ok(Some(_)))
        {
            let _ = fs::remove_file(self.token_path(&name));
        }
    }

    /// Remove what earlier sessions left: only in a real `.serat/`, only empty
    /// regular files with a token's name, only old ones.
    pub(crate) fn remove_stale_tokens(&self) {
        let dir = self.root.join(SERAT_DIR);
        if !fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir()) {
            return;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            return;
        };
        for entry in entries.flatten() {
            let named = entry.file_name().to_str().is_some_and(is_token_name);
            if !named {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            let old = meta
                .modified()
                .ok()
                .and_then(|at| SystemTime::now().duration_since(at).ok())
                .is_some_and(|age| age > STALE_AFTER);
            if meta.is_file() && meta.len() == 0 && old {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

pub(crate) fn is_token_name(name: &str) -> bool {
    name.strip_prefix(PREFIX).is_some_and(|hex| {
        hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// 64 bits that no other session has: `RandomState` is seeded from the OS.
fn random() -> u64 {
    use std::hash::{BuildHasher as _, Hasher as _};
    std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
}

/// Where an attempt is, for the tests that change the folder there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Directory,
    File,
    Look,
    Done,
    /// The thread has finished what it had to do.
    Waiting,
}

#[derive(Debug, Default)]
struct Stop(std::sync::atomic::AtomicBool);

impl Stop {
    fn is_set(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// An attempt that is running at the close stops at its next step.
    fn at(&self, step: Step, hook: &dyn Fn(Step)) -> io::Result<()> {
        hook(step);
        if self.is_set() {
            return Err(ErrorKind::Interrupted.into());
        }
        Ok(())
    }
}

/// The token's thread. Dropping this ends it.
#[derive(Debug)]
#[must_use]
pub struct TokenKeeper {
    proofs: Arc<Proofs>,
    stop: Arc<Stop>,
    pub(crate) thread: Option<std::thread::JoinHandle<()>>,
}

impl TokenKeeper {
    /// Look at the token now, as after a save: for a folder that is back. The same
    /// pause between two attempts applies.
    pub fn wake(&self) {
        self.proofs.saved();
    }
}

impl Drop for TokenKeeper {
    fn drop(&mut self) {
        {
            // Under the lock, so that the thread cannot miss it between look and wait.
            let _state = self.proofs.lock();
            self.stop.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        self.proofs.changed.notify_all();
        // Detached: nothing waits for a removal on a drive that does not answer.
        drop(self.thread.take());
    }
}
