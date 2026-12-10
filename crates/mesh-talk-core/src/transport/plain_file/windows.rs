use std::fs::File;
use std::io::{self, Seek as _};
use std::mem::size_of_val;
use std::os::windows::io::{AsRawHandle, AsRawSocket, FromRawHandle, OwnedHandle};
use std::ptr::{from_mut, from_ref, null, null_mut};
use tokio::net::TcpStream;
use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::Networking::WinSock::{
    LPFN_TRANSMITFILE, SIO_GET_EXTENSION_FUNCTION_POINTER, WSAGetLastError, WSAGetOverlappedResult,
    WSAID_TRANSMITFILE, WSAIoctl,
};
use windows_sys::Win32::System::IO::{CancelIoEx, OVERLAPPED, OVERLAPPED_0_0};
use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};

pub(in crate::transport) async fn send_range(
    stream: &TcpStream,
    file: &File,
    offset: u64,
    len: usize,
) -> io::Result<()> {
    if len == 0 {
        return Ok(());
    }
    // A zero OVERLAPPED offset can use the current position of a synchronous
    // file handle. The source owner reserves its cursor for this entire turn.
    let mut file = file;
    file.seek(io::SeekFrom::Start(offset))?;
    let socket = stream.as_raw_socket() as usize;
    let mut function: LPFN_TRANSMITFILE = None;
    let mut returned = 0;
    // SAFETY: all buffers are live and sized to the requested provider extension.
    let result = unsafe {
        WSAIoctl(
            socket,
            SIO_GET_EXTENSION_FUNCTION_POINTER,
            from_ref(&WSAID_TRANSMITFILE).cast(),
            size_of_val(&WSAID_TRANSMITFILE) as u32,
            from_mut(&mut function).cast(),
            size_of_val(&function) as u32,
            &mut returned,
            null_mut(),
            None,
        )
    };
    if result != 0 {
        return Err(socket_error());
    }
    let function = function.ok_or(io::ErrorKind::Unsupported)?;

    // SAFETY: unnamed, manual-reset event with default security.
    let event = unsafe { CreateEventW(null(), 1, 0, null()) };
    if event.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the returned event handle is owned by us.
    let event = unsafe { OwnedHandle::from_raw_handle(event) };
    let mut request = Request {
        overlapped: Box::new(OVERLAPPED {
            Anonymous: windows_sys::Win32::System::IO::OVERLAPPED_0 {
                Anonymous: OVERLAPPED_0_0 {
                    Offset: offset as u32,
                    OffsetHigh: (offset >> 32) as u32,
                },
            },
            // Suppress IOCP packets for this request. Tokio owns the socket's
            // completion port and cannot interpret our OVERLAPPED structure.
            hEvent: event.as_raw_handle().map_addr(|addr| addr | 1),
            ..Default::default()
        }),
        event,
        stream,
        file,
        pending: false,
    };
    // SAFETY: the guard keeps both handles and the heap-allocated OVERLAPPED
    // alive until the operation completes, including cancellation.
    let result = unsafe {
        function(
            socket,
            request.file.as_raw_handle(),
            len as u32,
            0,
            &raw mut *request.overlapped,
            null(),
            0,
        )
    };
    if result == 0 {
        let error = socket_error();
        if error.raw_os_error() != Some(windows_sys::Win32::Networking::WinSock::WSA_IO_PENDING) {
            return Err(error);
        }
        request.pending = true;
        let event = request.event.try_clone()?;
        tokio::task::spawn_blocking(move || wait_for(&event))
            .await
            .map_err(io::Error::other)??;
        request.pending = false;
    }
    let mut transferred = 0;
    let mut flags = 0;
    // SAFETY: the operation has completed and all pointers and handles remain live.
    let result = unsafe {
        WSAGetOverlappedResult(
            socket,
            &raw const *request.overlapped,
            &mut transferred,
            0,
            &mut flags,
        )
    };
    if result == 0 {
        return Err(socket_error());
    }
    if transferred as usize != len {
        return Err(io::ErrorKind::WriteZero.into());
    }
    Ok(())
}

struct Request<'a> {
    overlapped: Box<OVERLAPPED>,
    event: OwnedHandle,
    stream: &'a TcpStream,
    file: &'a File,
    pending: bool,
}

// SAFETY: the kernel references the heap allocation, which stays at a fixed
// address if the task moves. The borrowed handles and event remain valid.
unsafe impl Send for Request<'_> {}

impl Drop for Request<'_> {
    fn drop(&mut self) {
        if self.pending {
            // SAFETY: the socket remains borrowed and this exact request was submitted.
            unsafe {
                CancelIoEx(
                    self.stream.as_raw_socket() as usize as _,
                    &raw const *self.overlapped,
                );
            }
            // Even if completion raced with cancellation, the event must be
            // signaled before the OVERLAPPED storage can be released.
            if wait_for(&self.event).is_err() {
                std::process::abort();
            }
        }
    }
}

fn wait_for(event: &OwnedHandle) -> io::Result<()> {
    // SAFETY: the event is live for the duration of the wait.
    if unsafe { WaitForSingleObject(event.as_raw_handle(), INFINITE) } == WAIT_OBJECT_0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn socket_error() -> io::Error {
    // SAFETY: this reads the last Winsock error for the current thread.
    io::Error::from_raw_os_error(unsafe { WSAGetLastError() })
}
