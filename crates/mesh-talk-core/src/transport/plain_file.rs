//! Native I/O for the exact-length ranges negotiated by the attachment session.

use std::fs::File;
use std::io;
use tokio::net::TcpStream;

const WINDOW: u64 = 4 * 1024 * 1024;

pub(crate) enum ReceiveError {
    Storage(io::Error),
    Channel(super::TransportError),
}

/// Transfer-scoped filesystem work cannot outlive the staging claim. Let the
/// multithreaded runtime hand off its scheduler while the caller waits on a
/// blocking syscall. Current-thread embedders retain synchronous ownership.
pub(crate) fn with_staged_file_io<T>(operation: impl FnOnce() -> T) -> T {
    use tokio::runtime::{Handle, RuntimeFlavor};

    if Handle::try_current()
        .is_ok_and(|handle| handle.runtime_flavor() == RuntimeFlavor::MultiThread)
    {
        tokio::task::block_in_place(operation)
    } else {
        operation()
    }
}

pub(crate) struct ReceiveFile {
    #[cfg(target_os = "linux")]
    pipe: Pipe,
    view: Option<memmap2::MmapMut>,
    base: u64,
    size: u64,
    dirty: bool,
}

impl ReceiveFile {
    pub(crate) fn new(size: u64) -> io::Result<Self> {
        Ok(Self {
            #[cfg(target_os = "linux")]
            pipe: Pipe::new()?,
            view: None,
            base: 0,
            size,
            dirty: false,
        })
    }

    pub(crate) fn resize(file: &File, size: u64) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        if size != 0 {
            use std::os::fd::AsRawFd as _;
            // SAFETY: the descriptor is live and the validated length fits off_t.
            let result = unsafe { libc::posix_fallocate(file.as_raw_fd(), 0, size as libc::off_t) };
            if result != 0 {
                return Err(io::Error::from_raw_os_error(result));
            }
        }
        #[cfg(target_os = "macos")]
        if size != 0 {
            use std::os::fd::AsRawFd as _;
            let mut reservation = libc::fstore_t {
                fst_flags: libc::F_ALLOCATEALL,
                fst_posmode: libc::F_PEOFPOSMODE,
                fst_offset: 0,
                fst_length: size as libc::off_t,
                fst_bytesalloc: 0,
            };
            // SAFETY: the descriptor and reservation pointer are live.
            if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_PREALLOCATE, &mut reservation) } == -1
            {
                return Err(io::Error::last_os_error());
            }
        }
        #[cfg(windows)]
        if size != 0 {
            use std::os::windows::io::AsRawHandle as _;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_ALLOCATION_INFO, FileAllocationInfo, SetFileInformationByHandle,
            };
            let reservation = FILE_ALLOCATION_INFO {
                AllocationSize: size as i64,
            };
            // SAFETY: the file handle and the fixed-size typed reservation are valid.
            if unsafe {
                SetFileInformationByHandle(
                    file.as_raw_handle(),
                    FileAllocationInfo,
                    std::ptr::from_ref(&reservation).cast(),
                    std::mem::size_of_val(&reservation) as u32,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        file.set_len(size)
    }

    fn range(&mut self, file: &File, offset: u64, len: usize) -> io::Result<&mut [u8]> {
        let end = offset
            .checked_add(len as u64)
            .filter(|&end| end <= self.size)
            .ok_or(io::ErrorKind::InvalidInput)?;
        if len == 0 {
            return Ok(&mut []);
        }
        if self
            .view
            .as_ref()
            .is_none_or(|view| offset < self.base || end > self.base + view.len() as u64)
        {
            self.flush()?;
            let base = offset / WINDOW * WINDOW;
            let count = (base + WINDOW).max(end).min(self.size) - base;
            // SAFETY: the delivery owner exclusively uses this private part file,
            // sets its length before opening a mapping, and drops views before publication.
            self.view = Some(unsafe {
                memmap2::MmapOptions::new()
                    .offset(base)
                    .len(count as usize)
                    .map_mut(file)?
            });
            self.base = base;
        }
        let start = (offset - self.base) as usize;
        Ok(&mut self.view.as_mut().unwrap()[start..start + len])
    }

    pub(crate) fn inspect(&mut self, file: &File, offset: u64, len: usize) -> io::Result<&[u8]> {
        self.range(file, offset, len).map(|bytes| &*bytes)
    }

    pub(crate) fn flush(&mut self) -> io::Result<()> {
        if self.dirty
            && let Some(view) = &self.view
        {
            #[cfg(windows)]
            // FlushViewOfFile submits these pages before a view rolls over.
            // The checkpoint owner then syncs the file before saving any bits.
            with_staged_file_io(|| view.flush_async())?;
            #[cfg(not(windows))]
            with_staged_file_io(|| view.flush())?;
            self.dirty = false;
        }
        Ok(())
    }

    pub(crate) async fn receive(
        &mut self,
        stream: &mut TcpStream,
        file: &File,
        offset: u64,
        len: usize,
    ) -> Result<&[u8], ReceiveError> {
        #[cfg(target_os = "linux")]
        {
            self.pipe.receive(stream, file, offset, len).await?;
            Ok(self
                .range(file, offset, len)
                .map_err(ReceiveError::Storage)?)
        }
        #[cfg(not(target_os = "linux"))]
        {
            use tokio::io::AsyncReadExt as _;
            // Map first so a previous window is flushed before marking the new
            // window dirty, including when a short read or cancellation occurs.
            self.range(file, offset, len)
                .map_err(ReceiveError::Storage)?;
            self.dirty = true;
            let bytes = self
                .range(file, offset, len)
                .map_err(ReceiveError::Storage)?;
            stream
                .read_exact(bytes)
                .await
                .map_err(|error| ReceiveError::Channel(error.into()))?;
            Ok(bytes)
        }
    }

    pub(crate) async fn checksum(&mut self, file: &File) -> io::Result<[u8; 32]> {
        use sha2::Digest as _;
        self.flush()?;
        let mut hash = sha2::Sha256::new();
        for offset in (0..self.size).step_by(WINDOW as usize) {
            let len = (self.size - offset).min(WINDOW) as usize;
            with_staged_file_io(|| {
                hash.update(self.range(file, offset, len)?);
                Ok::<_, io::Error>(())
            })?;
            tokio::task::yield_now().await;
        }
        Ok(hash.finalize().into())
    }
}

#[cfg(target_os = "linux")]
struct Pipe(std::os::fd::OwnedFd, std::os::fd::OwnedFd);

#[cfg(target_os = "linux")]
impl Pipe {
    fn new() -> io::Result<Self> {
        use std::os::fd::FromRawFd as _;
        let mut fds = [-1; 2];
        // SAFETY: pipe2 receives space for two descriptors. On success we take sole ownership.
        unsafe {
            if libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(
                std::os::fd::OwnedFd::from_raw_fd(fds[0]),
                std::os::fd::OwnedFd::from_raw_fd(fds[1]),
            ))
        }
    }

    async fn receive(
        &self,
        stream: &TcpStream,
        file: &File,
        offset: u64,
        mut len: usize,
    ) -> Result<(), ReceiveError> {
        use std::os::fd::AsRawFd as _;
        let mut position = offset as libc::loff_t;
        while len != 0 {
            let filled = stream
                .async_io(tokio::io::Interest::READABLE, || {
                    splice(
                        stream.as_raw_fd(),
                        self.1.as_raw_fd(),
                        std::ptr::null_mut(),
                        len,
                    )
                })
                .await
                .map_err(|error| ReceiveError::Channel(error.into()))?;
            if filled == 0 {
                return Err(ReceiveError::Channel(
                    io::Error::from(io::ErrorKind::UnexpectedEof).into(),
                ));
            }
            with_staged_file_io(|| {
                let mut pending = filled;
                while pending != 0 {
                    let written =
                        splice(self.0.as_raw_fd(), file.as_raw_fd(), &mut position, pending)?;
                    if written == 0 {
                        return Err(io::ErrorKind::WriteZero.into());
                    }
                    pending -= written;
                }
                Ok::<_, io::Error>(())
            })
            .map_err(ReceiveError::Storage)?;
            len -= filled;
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn splice(
    input: std::os::fd::RawFd,
    output: std::os::fd::RawFd,
    position: *mut libc::loff_t,
    len: usize,
) -> io::Result<usize> {
    loop {
        // SAFETY: both descriptors are borrowed from live owners. The output
        // position is null for pipes or points to the caller's local offset.
        let count = unsafe {
            libc::splice(
                input,
                std::ptr::null_mut(),
                output,
                position,
                len,
                libc::SPLICE_F_MOVE | libc::SPLICE_F_NONBLOCK,
            )
        };
        if count >= 0 {
            return Ok(count as usize);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(super) use windows::send_range as transmit_file;

#[cfg(test)]
mod staged_io_tests {
    use super::with_staged_file_io;

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn slow_staged_io_yields_the_worker_to_independent_network_tasks() {
        let (entered, wait_for_disk) = tokio::sync::oneshot::channel();
        let (release_disk, stalled_disk) = std::sync::mpsc::channel();
        let io = tokio::spawn(async move {
            with_staged_file_io(|| {
                entered.send(()).unwrap();
                stalled_disk.recv_timeout(std::time::Duration::from_secs(2))
            })
        });
        wait_for_disk.await.unwrap();
        tokio::spawn(async move { release_disk.send(()).unwrap() })
            .await
            .unwrap();
        io.await
            .unwrap()
            .expect("unrelated async work must run during native storage waits");
    }
}
