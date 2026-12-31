//! The identity of a directory as the filesystem knows it (task #96).
//!
//! Two paths that reach one directory -- a case-insensitive mount, a bind mount, a
//! symlink -- have the same [`FileIdentity`]; the application keys "one index writer per
//! vault" by it. It is a plain value read once with no handle kept, so holding it never
//! pins the directory (a removable volume can still be ejected).

use std::path::Path;

/// `(volume, file)`: device and inode on Unix, volume serial number and file index on
/// Windows. Opaque; compare for equality only.
///
/// On ReFS the 64-bit file index is not guaranteed unique (`FileIdInfo` gives the
/// 128-bit id); using it is a follow-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileIdentity(u64, u64);

impl FileIdentity {
    /// Read the identity of the directory at `path`, or `None` if it cannot be read.
    #[must_use]
    pub fn of_dir(path: &Path) -> Option<Self> {
        imp::of_dir(path)
    }
}

#[cfg(unix)]
mod imp {
    use super::FileIdentity;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    pub(super) fn of_dir(path: &Path) -> Option<FileIdentity> {
        let meta = std::fs::metadata(path).ok()?;
        Some(FileIdentity(meta.dev(), meta.ino()))
    }
}

#[cfg(windows)]
mod imp {
    use super::FileIdentity;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::Path;

    /// `FILE_FLAG_BACKUP_SEMANTICS`: required to open a directory by handle.
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;

    // Opens a directory and reads no bytes (ADR-0018 item 4).
    #[allow(clippy::disallowed_methods)]
    pub(super) fn of_dir(path: &Path) -> Option<FileIdentity> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(BACKUP_SEMANTICS)
            .open(path)
            .ok()?;
        // The handle is dropped at the end of this function: only the numbers stay.
        let info = winapi_util::file::information(&file).ok()?;
        Some(FileIdentity(info.volume_serial_number(), info.file_index()))
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    use super::FileIdentity;
    use std::path::Path;

    pub(super) fn of_dir(_path: &Path) -> Option<FileIdentity> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_directory_has_one_identity_and_two_have_two() {
        let dir = tempfile::tempdir().expect("tmp");
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::create_dir(&a).expect("a");
        std::fs::create_dir(&b).expect("b");
        let id = FileIdentity::of_dir(&a).expect("identity");
        assert_eq!(
            Some(id),
            FileIdentity::of_dir(&a.join(".").join("..").join("a"))
        );
        assert_ne!(Some(id), FileIdentity::of_dir(&b));
        assert_eq!(FileIdentity::of_dir(&dir.path().join("missing")), None);
    }

    // Task #394, architecture §3.4: two reads that differ, or one that fails, give none.
    #[test]
    fn a_vault_has_an_identity_only_if_two_reads_agree() {
        let dir = tempfile::tempdir().expect("dir");
        let (one, two) = (dir.path().join("one"), dir.path().join("two"));
        std::fs::create_dir(&one).expect("one");
        std::fs::create_dir(&two).expect("two");
        let (a, b) = (FileIdentity::of_dir(&one), FileIdentity::of_dir(&two));
        for (reads, want) in [
            ([a, a], a),
            ([a, b], None),
            ([a, None], None),
            ([None, a], None),
        ] {
            let mut reads = reads.into_iter();
            let vault = crate::Vault::reading_identity(&one, crate::IgnoreRules::new(), |_| {
                reads.next().flatten()
            })
            .expect("vault");
            assert_eq!(vault.identity(), want);
        }
    }
}
