use std::ffi::CStr;

/// Accept only the caller's record and borrow the name from its bounded storage.
/// Neither pointer returned by the password database is dereferenced.
pub(super) fn from_lookup<'a>(
    status: libc::c_int,
    record: &libc::passwd,
    result: *const libc::passwd,
    buffer: &'a [u8],
) -> Option<&'a CStr> {
    if status != 0 || !std::ptr::eq(result, record) || record.pw_name.is_null() {
        return None;
    }

    let start = record.pw_name.addr().checked_sub(buffer.as_ptr().addr())?;
    CStr::from_bytes_until_nul(buffer.get(start..)?)
        .ok()
        .filter(|name| !name.is_empty())
}
