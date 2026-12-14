//! Split only encrypted bytes. The selected file is published last, and all
//! parts are authenticated as one archive before restore can publish a user.
use super::{CommandError, sync_directory};
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

const MAGIC: &[u8; 8] = b"MTVOLS1\0";
const PART_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_PARTS: usize = 130;

fn part_path(first: &Path, index: usize) -> PathBuf {
    let mut path = first.as_os_str().to_owned();
    if index != 0 {
        path.push(format!(".{:03}", index + 1));
    }
    path.into()
}

pub(super) struct Output {
    parts: Vec<NamedTempFile>,
    limit: u64,
    used: u64,
    pub bytes: u64,
}
impl Output {
    pub fn new(parent: &Path, split: bool) -> io::Result<Self> {
        let mut first = NamedTempFile::new_in(parent)?;
        let used = if split {
            first.write_all(MAGIC)?;
            first.write_all(&[0; 2])?;
            10
        } else {
            0
        };
        Ok(Self {
            parts: vec![first],
            limit: if split { PART_BYTES } else { u64::MAX },
            used,
            bytes: used,
        })
    }
    pub fn count(&self) -> usize {
        self.parts.len()
    }
    pub fn verify_source(&mut self) -> io::Result<impl Read> {
        if self.limit != u64::MAX {
            let count = self.count() as u16;
            self.parts[0].seek(io::SeekFrom::Start(8))?;
            self.parts[0].write_all(&count.to_be_bytes())?;
        }
        for part in &self.parts {
            part.as_file().sync_all()?;
        }
        Input::new(
            self.parts.iter().map(|f| f.path().to_owned()).collect(),
            self.limit != u64::MAX,
        )
    }
    pub fn publish(self, path: &Path, parent: &Path) -> Result<(), CommandError> {
        let mut published = Vec::new();
        let result = (|| {
            for (index, part) in self.parts.into_iter().enumerate().rev() {
                let dest = part_path(path, index);
                part.persist_noclobber(&dest).map_err(|err| {
                    if err.error.kind() == io::ErrorKind::AlreadyExists {
                        CommandError::InvalidInput("A backup already exists at this path".into())
                    } else {
                        CommandError::Io("Could not publish backup file".into())
                    }
                })?;
                published.push(dest);
            }
            sync_directory(parent)
                .map_err(|_| CommandError::Io("Could not sync backup folder".into()))
        })();
        if result.is_err() {
            for path in published.into_iter().rev() {
                let _ = fs::remove_file(path);
            }
            let _ = sync_directory(parent);
        }
        result
    }
}
impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        if self.used == self.limit {
            if self.count() >= MAX_PARTS {
                return Err(io::Error::other("too many backup parts"));
            }
            let next = NamedTempFile::new_in(self.parts[0].path().parent().unwrap())?;
            self.parts.push(next);
            self.used = 0;
        }
        let n = (self.limit - self.used).min(bytes.len() as u64) as usize;
        let n = self.parts.last_mut().unwrap().write(&bytes[..n])?;
        self.used += n as u64;
        self.bytes += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.parts.last_mut().unwrap().flush()
    }
}

struct Input {
    file: File,
    rest: std::vec::IntoIter<PathBuf>,
}
impl Input {
    fn new(paths: Vec<PathBuf>, split: bool) -> io::Result<Self> {
        let mut rest = paths.into_iter();
        let mut file = File::open(rest.next().unwrap())?;
        if split {
            file.seek(io::SeekFrom::Start(10))?;
        }
        Ok(Self { file, rest })
    }
}
impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let n = self.file.read(buf)?;
            if n != 0 || buf.is_empty() {
                return Ok(n);
            }
            let Some(next) = self.rest.next() else {
                return Ok(0);
            };
            self.file = File::open(next)?;
        }
    }
}
pub(super) fn open(path: &Path) -> Result<impl Read, CommandError> {
    let unavailable = || CommandError::Io("Could not open backup".into());
    let mut header = [0; 10];
    let mut file = File::open(path).map_err(|_| unavailable())?;
    file.read_exact(&mut header).map_err(|_| unavailable())?;
    if &header[..8] != MAGIC {
        file.rewind().map_err(|_| unavailable())?;
        return Ok(Input {
            file,
            rest: Vec::new().into_iter(),
        });
    }
    let count = u16::from_be_bytes([header[8], header[9]]) as usize;
    if !(1..=MAX_PARTS).contains(&count) {
        return Err(unavailable());
    }
    let mut rest = Vec::new();
    for index in 1..count {
        let part = part_path(path, index);
        if !part
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() > 0 && m.len() <= PART_BYTES)
        {
            return Err(CommandError::Io(format!(
                "Missing or invalid backup part .{:03}",
                index + 1
            )));
        }
        rest.push(part);
    }
    Ok(Input {
        file,
        rest: rest.into_iter(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_roundtrip_missing_part_and_collision() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("move.mtbackup");
        let make = || {
            let mut out = Output::new(dir.path(), true).unwrap();
            out.limit = 16;
            out.write_all(&[42; 32]).unwrap();
            let mut data = Vec::new();
            out.verify_source().unwrap().read_to_end(&mut data).unwrap();
            assert_eq!(data, vec![42; 32]);
            out
        };
        fs::write(part_path(&path, 1), b"existing").unwrap();
        assert!(make().publish(&path, dir.path()).is_err());
        assert!(!path.exists() && !part_path(&path, 2).exists());
        assert_eq!(fs::read(part_path(&path, 1)).unwrap(), b"existing");
        fs::remove_file(part_path(&path, 1)).unwrap();
        make().publish(&path, dir.path()).unwrap();
        let mut data = Vec::new();
        open(&path).unwrap().read_to_end(&mut data).unwrap();
        assert_eq!(data, vec![42; 32]);
        fs::remove_file(part_path(&path, 1)).unwrap();
        assert!(open(&path).is_err());
    }
}
