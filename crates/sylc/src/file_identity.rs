//! File identity within one command. Keep no handles between probes.
use std::{fs, io, path::Path};

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct FileIdentity(Key);

impl FileIdentity {
    pub(crate) fn at(path: &Path) -> io::Result<Self> {
        probe(path, None).map(Self)
    }

    pub(crate) fn opened(path: &Path, file: &fs::File) -> io::Result<Self> {
        probe(path, Some(file)).map(Self)
    }
}

#[cfg(any(unix, windows))]
type Key = (u64, u64);
#[cfg(not(any(unix, windows)))]
type Key = std::path::PathBuf;

#[cfg(unix)]
fn probe(path: &Path, opened: Option<&fs::File>) -> io::Result<Key> {
    use std::os::unix::fs::MetadataExt;
    let metadata = match opened {
        Some(file) => file.metadata()?,
        None => fs::metadata(path)?,
    };
    Ok((metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
fn probe(path: &Path, opened: Option<&fs::File>) -> io::Result<Key> {
    use std::os::windows::fs::OpenOptionsExt;
    // Request metadata access only, including for directory inputs.
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let probe;
    let file = match opened {
        Some(file) => file,
        None => {
            probe = fs::File::options()
                .access_mode(0)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(path)?;
            &probe
        }
    };
    let info = winapi_util::file::information(file)
        .map_err(|err| io::Error::other(format!("cannot identify {}: {err}", path.display())))?;
    windows_key(path, info.volume_serial_number(), info.file_index())
}

// A missing index cannot distinguish unrelated files on the same volume.
// Check this case independently of Windows API availability on the test host.
#[cfg(any(windows, test))]
fn windows_key(path: &Path, volume: u64, index: u64) -> io::Result<(u64, u64)> {
    if index == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("file identity unavailable for {}", path.display()),
        ));
    }
    Ok((volume, index))
}

#[cfg(not(any(unix, windows)))]
fn probe(path: &Path, _opened: Option<&fs::File>) -> io::Result<Key> {
    fs::canonicalize(path)
}

#[cfg(test)]
#[path = "file_identity_tests.rs"]
mod tests;
