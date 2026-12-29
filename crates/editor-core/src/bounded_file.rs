use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const READ_BYTES: usize = 64 * 1024;

#[derive(Clone)]
pub(crate) struct Source {
    requested: PathBuf,
    target: PathBuf,
    metadata: Metadata,
    limit: u64,
    #[cfg(windows)]
    identity: source_formats::file_publication::FileIdentity,
}

fn same_metadata(before: &Metadata, after: &Metadata) -> bool {
    let same = after.is_file()
        && before.len() == after.len()
        && before.modified().ok() == after.modified().ok();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        same && (
            before.dev(),
            before.ino(),
            before.ctime(),
            before.ctime_nsec(),
        ) == (after.dev(), after.ino(), after.ctime(), after.ctime_nsec())
    }
    #[cfg(not(unix))]
    same
}

#[cfg(unix)]
fn open_target(path: &Path) -> io::Result<File> {
    use rustix::fs::OFlags;
    use std::os::unix::fs::OpenOptionsExt;

    fs::OpenOptions::new()
        .read(true)
        .custom_flags((OFlags::NONBLOCK | OFlags::NOFOLLOW).bits() as i32)
        .open(path)
}

#[cfg(windows)]
fn open_target(path: &Path) -> io::Result<File> {
    source_formats::file_publication::windows::open_file(path)
}

#[cfg(not(any(unix, windows)))]
fn open_target(_path: &Path) -> io::Result<File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Bounded opened-target reads require Unix",
    ))
}

impl Source {
    pub(crate) fn target(&self) -> &Path {
        &self.target
    }

    pub(crate) fn verify(&self) -> io::Result<()> {
        if self.requested.canonicalize()? != self.target
            || !same_metadata(&self.metadata, &fs::symlink_metadata(&self.target)?)
        {
            return Err(io::Error::other("File changed since it was loaded"));
        }
        #[cfg(windows)]
        if source_formats::file_publication::FileIdentity::from_file(&open_target(&self.target)?)?
            != self.identity
        {
            return Err(io::Error::other("File changed since it was loaded"));
        }
        Ok(())
    }

    pub(crate) fn capture(path: &Path, limit: u64) -> io::Result<Self> {
        let requested = std::path::absolute(path)?;
        let target = requested.canonicalize()?;
        let metadata = fs::symlink_metadata(&target)?;
        if !metadata.is_file() || metadata.len() > limit {
            return Err(io::Error::other(format!(
                "Choose a regular file no larger than {limit} bytes"
            )));
        }
        #[cfg(windows)]
        let identity =
            source_formats::file_publication::FileIdentity::from_file(&open_target(&target)?)?;
        let source = Self {
            requested,
            target,
            metadata,
            limit,
            #[cfg(windows)]
            identity,
        };
        #[cfg(windows)]
        source.verify()?;
        Ok(source)
    }

    pub(crate) fn capture_written(path: &Path, writer: File, limit: u64) -> io::Result<Self> {
        #[cfg(windows)]
        let identity = {
            let identity = source_formats::file_publication::FileIdentity::from_file(&writer)?;
            drop(writer);
            identity
        };
        let source = Self::capture(path, limit)?;
        #[cfg(windows)]
        if source.identity != identity {
            return Err(io::Error::other("File changed after writing"));
        }
        #[cfg(not(windows))]
        source.verify_opened(&writer)?;
        Ok(source)
    }

    fn verify_opened(&self, file: &File) -> io::Result<()> {
        if !same_metadata(&self.metadata, &file.metadata()?) {
            return Err(io::Error::other("File changed while opening"));
        }
        #[cfg(windows)]
        if source_formats::file_publication::FileIdentity::from_file(file)? != self.identity {
            return Err(io::Error::other("File changed while opening"));
        }
        Ok(())
    }

    pub(crate) fn read(self) -> io::Result<Vec<u8>> {
        self.read_controlled(|| Ok(()))
    }

    pub(crate) fn read_controlled(
        self,
        mut checkpoint: impl FnMut() -> io::Result<()>,
    ) -> io::Result<Vec<u8>> {
        checkpoint()?;
        let file = open_target(&self.target)?;
        self.verify_opened(&file)?;
        let maximum = self
            .metadata
            .len()
            .checked_add(1)
            .ok_or_else(|| io::Error::other("File byte limit overflow"))?;
        let size = usize::try_from(self.metadata.len()).map_err(|error| {
            io::Error::other(format!("File size cannot fit in memory: {error}"))
        })?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size).map_err(|error| {
            io::Error::other(format!("Could not allocate {size} bytes for file: {error}"))
        })?;
        let mut reader = (&file).take(maximum);
        let mut buffer = [0; READ_BYTES];
        loop {
            checkpoint()?;
            let count = reader.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            if count > size - bytes.len() {
                return Err(io::Error::other("File grew while reading"));
            }
            bytes.extend_from_slice(&buffer[..count]);
        }
        if bytes.len() as u64 > self.limit {
            return Err(io::Error::other(format!(
                "File exceeds the {}-byte limit",
                self.limit
            )));
        }
        if bytes.len() as u64 != self.metadata.len()
            || !same_metadata(&self.metadata, &file.metadata()?)
        {
            return Err(io::Error::other("File changed while reading"));
        }
        self.verify()?;
        checkpoint()?;
        Ok(bytes)
    }
}
