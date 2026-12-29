//! Installation-local file family. Reservation, rotation and owner locks
//! follow the Sled retention contract. One complete record is one write.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use time::{OffsetDateTime, macros::format_description};

const SUBSYSTEM: &str = "tiny";

const MAX_BYTES: usize = 10 * 1024 * 1024;
const ARCHIVES: u8 = 3;

pub(super) struct LogFile {
    path: PathBuf,
    file: Option<File>,
    bytes: usize,
    _owner: File,
}

impl LogFile {
    pub(super) fn open(directory: &Path) -> io::Result<Self> {
        fs::create_dir_all(directory)?;
        let pid = std::process::id();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let timestamp = OffsetDateTime::now_utc()
                .format(format_description!(
                    "[year][month][day]-[hour][minute][second]"
                ))
                .map_err(io::Error::other)?;
            let path = directory.join(format!("{SUBSYSTEM}-{timestamp}-{pid}.log"));
            match Self::reserve(path) {
                // A recycled PID can collide within the same UTC second. Wait for
                // a new timestamp so the filename still describes the invocation.
                Err(error)
                    if error.kind() == io::ErrorKind::AlreadyExists
                        && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(25));
                }
                result => return result,
            }
        }
    }

    fn reserve(path: PathBuf) -> io::Result<Self> {
        let _directory_guard = lock_directory(path.parent().unwrap())?;
        // Reserve the whole namespace, including archives. Housekeeping uses the
        // same directory lock while opening or unlinking a family marker.
        for segment in 0..=ARCHIVES {
            match fs::symlink_metadata(segment_path(&path, segment)) {
                Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }

        let owner_path = path.with_extension("log.lock");
        let owner = create(&owner_path)?;
        match owner.lock().and_then(|()| create(&path)) {
            Ok(file) => Ok(Self {
                path,
                file: Some(file),
                bytes: 0,
                _owner: owner,
            }),
            Err(error) => {
                let _ = fs::remove_file(owner_path);
                Err(error)
            }
        }
    }

    fn rotate(&mut self) -> io::Result<()> {
        for segment in (1..ARCHIVES).rev() {
            match fs::rename(
                segment_path(&self.path, segment),
                segment_path(&self.path, segment + 1),
            ) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        fs::rename(&self.path, segment_path(&self.path, 1))?;
        self.file = None;
        self.bytes = 0;
        Ok(())
    }
}

// Each write contains a single formatted record.
impl Write for LogFile {
    fn write(&mut self, record: &[u8]) -> io::Result<usize> {
        if self.bytes + record.len() > MAX_BYTES {
            self.rotate()?;
        }
        // If reopening after a rotation failed, retry creation on the next
        // record without shifting the archives again.
        if self.file.is_none() {
            self.file = Some(create(&self.path)?);
        }
        let file = self.file.as_mut().unwrap();
        if let Err(error) = file.write_all(record) {
            // Keep the previous records intact when a partial write can be undone.
            if file.set_len(self.bytes as u64).is_err() {
                self.bytes = file.metadata()?.len() as usize;
            }
            return Err(error);
        }
        self.bytes += record.len();
        Ok(record.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn create(path: &Path) -> io::Result<File> {
    private_options().append(true).create_new(true).open(path)
}

fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    options
}

fn lock_directory(directory: &Path) -> io::Result<File> {
    // This coordination file stays in place so each caller locks the same inode.
    let file = private_options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(".logging.lock"))?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // A stuck housekeeping process must not block service readiness.
    let deadline = Instant::now() + Duration::from_millis(150);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn segment_path(path: &Path, segment: u8) -> PathBuf {
    if segment == 0 {
        path.to_owned()
    } else {
        path.with_extension(format!("log.{segment}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archives_block_reuse_and_rotation_keeps_three_complete_segments() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp
            .path()
            .join(format!("{SUBSYSTEM}-20261221-020003-33.log"));
        let mut writer = LogFile::reserve(path.clone()).unwrap();
        let marker = File::open(path.with_extension("log.lock")).unwrap();
        assert!(marker.try_lock().is_err());
        for n in 0..5 {
            writer.bytes = MAX_BYTES;
            writer
                .write_all(format!("record {n}\n").as_bytes())
                .unwrap();
        }
        drop(writer);
        marker.try_lock().unwrap();
        for segment in 0..=ARCHIVES {
            assert_eq!(
                fs::read_to_string(segment_path(&path, segment)).unwrap(),
                format!("record {}\n", 4 - segment)
            );
        }
        assert!(!segment_path(&path, 4).exists());
        drop(marker);
        fs::remove_file(&path).unwrap();
        fs::remove_file(path.with_extension("log.lock")).unwrap();
        assert!(
            matches!(LogFile::reserve(path.clone()),Err(error) if error.kind()==io::ErrorKind::AlreadyExists)
        );
        assert!(segment_path(&path, 1).exists());
    }
}
