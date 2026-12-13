//! Available space for the account running this process, sampled at admission.

use std::{io, path::Path};

#[cfg(unix)]
pub(crate) fn available_bytes(directory: &Path) -> io::Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let directory = std::ffi::CString::new(directory.as_os_str().as_bytes())?;
    let mut volume = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // The input is NUL-terminated and the output is initialized on success.
    if unsafe { libc::statvfs(directory.as_ptr(), volume.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let volume = unsafe { volume.assume_init() };
    let bytes = u128::from(volume.f_bavail) * u128::from(volume.f_frsize);
    Ok(u64::try_from(bytes).unwrap_or(u64::MAX))
}

#[cfg(windows)]
pub(crate) fn available_bytes(directory: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let directory = directory.canonicalize()?;
    let directory: Vec<u16> = directory.as_os_str().encode_wide().chain([0]).collect();
    let mut available = 0;
    // The directory is NUL-terminated. Overall volume statistics are optional.
    if unsafe {
        GetDiskFreeSpaceExW(
            directory.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(available)
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn available_bytes(_: &Path) -> io::Result<u64> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Admission is a point-in-time estimate. Concurrent writes and filesystem
/// accounting can still fail later, so keep the actual write checks.
pub(crate) fn require(directory: &Path, needed: u64) -> io::Result<()> {
    if needed == 0 {
        return Ok(());
    }
    check(available_bytes(directory)?, needed)
}

pub(crate) fn check(available: u64, needed: u64) -> io::Result<()> {
    if available >= needed {
        return Ok(());
    }
    let missing = (needed - available).div_ceil(1024 * 1024);
    Err(io::Error::new(
        io::ErrorKind::StorageFull,
        format!("Not enough disk space. Free at least {missing} MiB and try again."),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn admission_counts_only_the_shortfall_and_allows_exact_capacity() {
        check(1 << 40, 1 << 40).unwrap();
        let error = check(1 << 40, (1 << 40) + 1).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        assert!(error.to_string().contains("1 MiB"));
        assert!(check(0, u64::MAX).is_err());
        require(Path::new("missing-volume"), 0).unwrap();
    }
}
