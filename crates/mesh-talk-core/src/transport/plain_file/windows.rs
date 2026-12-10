use std::cell::UnsafeCell;
use std::fs::File;
use std::io::{self, Seek as _};
use std::mem::size_of_val;
use std::net::Shutdown;
use std::os::windows::io::{AsRawHandle, AsRawSocket, FromRawHandle, OwnedHandle};
use std::ptr::{from_mut, from_ref, null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::net::TcpStream;
use tokio::sync::OwnedSemaphorePermit;
use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::Networking::WinSock::{
    LPFN_TRANSMITFILE, SIO_GET_EXTENSION_FUNCTION_POINTER, WSA_IO_PENDING, WSAGetLastError,
    WSAGetOverlappedResult, WSAID_TRANSMITFILE, WSAIoctl,
};
use windows_sys::Win32::System::IO::{CancelIoEx, OVERLAPPED, OVERLAPPED_0, OVERLAPPED_0_0};
use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};

pub(in crate::transport) async fn send_range(
    stream: TcpStream,
    file: &File,
    offset: u64,
    len: usize,
    capacity: Vec<Arc<OwnedSemaphorePermit>>,
) -> io::Result<TcpStream> {
    if len == 0 {
        return Ok(stream);
    }
    let request = Arc::new(Request::new(stream, file.try_clone()?, offset, capacity)?);
    let mut cancellation = CancelOnDrop(Some(Arc::clone(&request)));
    let task = tokio::task::spawn_blocking(move || {
        let result = request.send(offset, len);
        drop(request);
        result
    });
    let result = task.await.map_err(io::Error::other)?;
    let request = cancellation.0.take().unwrap();
    result?;
    Ok(Arc::into_inner(request)
        .expect("the blocking worker released its request")
        .stream)
}

struct Request {
    overlapped: UnsafeCell<OVERLAPPED>,
    event: OwnedHandle,
    stream: TcpStream,
    file: File,
    cancelled: AtomicBool,
    // Release the connection capacity after the socket and file handles.
    _capacity: Vec<Arc<OwnedSemaphorePermit>>,
}

// SAFETY: the Arc pins OVERLAPPED storage for both owners. The send worker
// gives its address to Winsock and waits for completion. The cancellation
// owner uses the address only for CancelIoEx, which can race completion.
unsafe impl Send for Request {}
unsafe impl Sync for Request {}

impl Request {
    fn new(
        stream: TcpStream,
        file: File,
        offset: u64,
        capacity: Vec<Arc<OwnedSemaphorePermit>>,
    ) -> io::Result<Self> {
        // SAFETY: unnamed, manual-reset event with default security.
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the returned event handle is owned by us.
        let event = unsafe { OwnedHandle::from_raw_handle(event) };
        Ok(Self {
            overlapped: UnsafeCell::new(OVERLAPPED {
                Anonymous: OVERLAPPED_0 {
                    Anonymous: OVERLAPPED_0_0 {
                        Offset: offset as u32,
                        OffsetHigh: (offset >> 32) as u32,
                    },
                },
                // Suppress completion packets for this OVERLAPPED on Tokio's IOCP.
                hEvent: event.as_raw_handle().map_addr(|addr| addr | 1),
                ..Default::default()
            }),
            event,
            stream,
            file,
            cancelled: AtomicBool::new(false),
            _capacity: capacity,
        })
    }

    fn send(&self, offset: u64, len: usize) -> io::Result<()> {
        if self.cancelled.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        // A zero OVERLAPPED offset can use the current position of a synchronous
        // file handle. The source owner reserves its cursor for this entire turn.
        let mut file = &self.file;
        file.seek(io::SeekFrom::Start(offset))?;
        let socket = self.stream.as_raw_socket() as usize;
        let function = transmit_function(socket)?.ok_or(io::ErrorKind::Unsupported)?;
        if self.cancelled.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::Interrupted.into());
        }

        // SAFETY: the request keeps the socket, source, event and OVERLAPPED
        // live until Winsock reports completion.
        let result = unsafe {
            function(
                socket,
                self.file.as_raw_handle(),
                len as u32,
                0,
                self.overlapped.get(),
                null(),
                0,
            )
        };
        if result == 0 {
            let error = socket_error();
            if error.raw_os_error() != Some(WSA_IO_PENDING) {
                return Err(error);
            }
            // The observer may have cancelled between the last check and
            // submission. Retry the cancellation now that the request exists.
            if self.cancelled.load(Ordering::SeqCst) {
                self.cancel_pending();
            }
            // SAFETY: the event is live and signals even on cancelled I/O.
            if unsafe { WaitForSingleObject(self.event.as_raw_handle(), INFINITE) } != WAIT_OBJECT_0
            {
                // Releasing the request without proven completion is unsafe.
                std::process::abort();
            }
        }

        let mut transferred = 0;
        let mut flags = 0;
        // SAFETY: the operation has completed and all pointers are live.
        let result = unsafe {
            WSAGetOverlappedResult(
                socket,
                self.overlapped.get(),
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

    fn cancel_pending(&self) {
        // SAFETY: both owners retain the socket and this exact OVERLAPPED, even
        // if cancellation finds no pending operation or races completion.
        unsafe {
            CancelIoEx(
                self.stream.as_raw_socket() as usize as _,
                self.overlapped.get(),
            );
        }
    }
}

struct CancelOnDrop(Option<Arc<Request>>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(request) = &self.0 {
            request.cancelled.store(true, Ordering::SeqCst);
            request.cancel_pending();
            // Retire the byte stream immediately. The worker still owns all
            // resources until Winsock signals actual completion.
            let _ = socket2::SockRef::from(&request.stream).shutdown(Shutdown::Both);
        }
    }
}

fn transmit_function(socket: usize) -> io::Result<LPFN_TRANSMITFILE> {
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
    Ok(function)
}

fn socket_error() -> io::Error {
    // SAFETY: this reads the last Winsock error for the current thread.
    io::Error::from_raw_os_error(unsafe { WSAGetLastError() })
}
