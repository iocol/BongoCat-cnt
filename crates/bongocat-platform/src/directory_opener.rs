use std::{borrow::Cow, fs, path::Path};

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum DirectoryOpenError {
    #[error("{}", Self::InvalidPath.as_str())]
    InvalidPath,
    #[error("{}", Self::DirectoryUnavailable.as_str())]
    DirectoryUnavailable,
    #[error("{}", Self::LaunchFailed.as_str())]
    LaunchFailed,
}

impl DirectoryOpenError {
    pub const ALL: [Self; 3] = [
        Self::InvalidPath,
        Self::DirectoryUnavailable,
        Self::LaunchFailed,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidPath => "directory_open_invalid_path",
            Self::DirectoryUnavailable => "directory_open_unavailable",
            Self::LaunchFailed => "directory_open_launch_failed",
        }
    }
}

/// Ask the operating system to open a directory in the file manager.
///
/// The call is synchronous and **must not be made from a GPUI callback holding
/// the framework's `App` borrow**: on Windows, `opener::open` calls
/// `ShellExecuteW`, which pumps the calling thread's Win32 message queue before
/// returning and can re-enter GPUI foreground tasks (`RefCell already borrowed`
/// panic / `0xc0000409`). Run this on a background thread or executor.
pub fn open_directory(path: &Path) -> Result<(), DirectoryOpenError> {
    open_directory_with(path, launch_directory)
}

fn open_directory_with(
    path: &Path,
    launch: impl FnOnce(&Path) -> Result<(), DirectoryOpenError>,
) -> Result<(), DirectoryOpenError> {
    if !path.is_absolute() {
        return Err(DirectoryOpenError::InvalidPath);
    }
    let canonical = fs::canonicalize(path).map_err(|_| DirectoryOpenError::DirectoryUnavailable)?;
    if !canonical.is_dir() {
        return Err(DirectoryOpenError::DirectoryUnavailable);
    }

    launch(&canonical)
}

fn launch_directory(path: &Path) -> Result<(), DirectoryOpenError> {
    #[cfg(target_os = "windows")]
    let target = strip_windows_verbatim_prefix(path);
    #[cfg(not(target_os = "windows"))]
    let target: Cow<'_, Path> = Cow::Borrowed(path);
    opener::open(target.as_ref()).map_err(|_| DirectoryOpenError::LaunchFailed)
}

#[cfg(any(target_os = "windows", test))]
fn strip_windows_verbatim_prefix(path: &Path) -> Cow<'_, Path> {
    if let Some(raw) = path.to_str()
        && let Some(rest) = raw.strip_prefix(r"\\?\")
    {
        let bytes = rest.as_bytes();
        // Only strip `\\?\C:\...` drive-letter verbatim paths; leave `\\?\UNC\...` intact.
        if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return Cow::Owned(std::path::PathBuf::from(rest));
        }
    }
    Cow::Borrowed(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn invalid_and_unavailable_paths_have_stable_anonymous_errors() {
        assert_eq!(
            open_directory(Path::new("relative")),
            Err(DirectoryOpenError::InvalidPath)
        );

        let base = tempdir().expect("temporary directory");
        let missing = base.path().join("missing");
        assert_eq!(
            open_directory(&missing),
            Err(DirectoryOpenError::DirectoryUnavailable)
        );
        let file = base.path().join("file.txt");
        fs::write(&file, b"file").expect("test file");
        assert_eq!(
            open_directory(&file),
            Err(DirectoryOpenError::DirectoryUnavailable)
        );

        for (error, expected) in [
            (
                DirectoryOpenError::InvalidPath,
                "directory_open_invalid_path",
            ),
            (
                DirectoryOpenError::DirectoryUnavailable,
                "directory_open_unavailable",
            ),
            (
                DirectoryOpenError::LaunchFailed,
                "directory_open_launch_failed",
            ),
        ] {
            assert_eq!(error.as_str(), expected);
            assert_eq!(error.to_string(), expected);
        }
        assert_eq!(DirectoryOpenError::ALL.len(), 3);
    }

    #[test]
    fn adapter_delegates_the_canonical_directory_to_the_system_opener() {
        let base = tempdir().expect("temporary directory");
        let canonical = base.path().canonicalize().expect("canonical directory");
        let mut launched = None;

        let result = open_directory_with(base.path(), |path| {
            launched = Some(path.to_owned());
            Ok(())
        });

        assert_eq!(result, Ok(()));
        assert_eq!(launched, Some(canonical));
    }

    #[test]
    fn strip_windows_verbatim_prefix_handles_drive_unc_and_regular_paths() {
        assert_eq!(
            strip_windows_verbatim_prefix(Path::new(r"\\?\C:\Users\test\data")).as_ref(),
            Path::new(r"C:\Users\test\data")
        );
        assert_eq!(
            strip_windows_verbatim_prefix(Path::new(r"\\?\UNC\server\share\dir")).as_ref(),
            Path::new(r"\\?\UNC\server\share\dir")
        );
        assert_eq!(
            strip_windows_verbatim_prefix(Path::new(r"C:\Users\test\data")).as_ref(),
            Path::new(r"C:\Users\test\data")
        );
    }
}
