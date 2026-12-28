//! Coarse installation details for certified siblings. Never read a machine
//! name, hardware serial number, browser user agent or network address here.
use mesh_talk_core::node::DeviceInfo;

pub(super) fn current() -> DeviceInfo {
    let version = crate::updates::current_build_version();
    let (platform, system_version) = system();
    DeviceInfo {
        platform: platform.into(),
        system_version,
        channel: if version.ends_with("-dev") {
            "dev"
        } else if version.contains("-nightly.") {
            "nightly"
        } else {
            "stable"
        }
        .into(),
        client: "desktop".into(),
        version: Some(version.into()),
    }
}

#[cfg(target_os = "macos")]
fn system() -> (&'static str, Option<String>) {
    let mut bytes = [0_u8; 64];
    let mut size = bytes.len();
    // SAFETY: read-only sysctl with a static NUL-terminated name and a writable,
    // length-delimited local buffer. Never trust length or contents on failure.
    let status = unsafe {
        libc::sysctlbyname(
            c"kern.osproductversion".as_ptr(),
            bytes.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    let version = bytes
        .get(..size)
        .filter(|_| status == 0)
        .and_then(|v| std::ffi::CStr::from_bytes_with_nul(v).ok())
        .and_then(|s| s.to_str().ok())
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit() || b == b'.'));
    ("macos", version.map(str::to_owned))
}

#[cfg(any(windows, test))]
fn windows_release(major: u32, minor: u32, build: u32, workstation: bool) -> String {
    match (major, minor, workstation) {
        (10, 0, true) if build >= 22000 => format!("11 ({build})"),
        (10, 0, true) => format!("10 ({build})"),
        _ => format!("{major}.{minor} ({build})"),
    }
}

#[cfg(windows)]
fn system() -> (&'static str, Option<String>) {
    use windows::Win32::System::SystemInformation::OSVERSIONINFOEXW;
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OSVERSIONINFOEXW) -> i32;
    }
    let mut info = OSVERSIONINFOEXW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOEXW>() as u32,
        ..Default::default()
    };
    // SAFETY: the OS writes only to the supplied size-tagged structure.
    let status = unsafe { RtlGetVersion(&mut info) };
    (
        "windows",
        (status == 0).then(|| {
            windows_release(
                info.dwMajorVersion,
                info.dwMinorVersion,
                info.dwBuildNumber,
                info.wProductType == 1,
            )
        }),
    )
}

#[cfg(any(target_os = "linux", test))]
fn linux_release(text: &str) -> (&'static str, Option<String>) {
    let field = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name))
            .map(|s| s.trim_matches('"'))
    };
    let platform = match field("ID=") {
        Some("ubuntu") => "ubuntu",
        Some("debian") => "debian",
        Some("fedora") => "fedora",
        _ => return ("linux", None),
    };
    let version = field("VERSION_ID=").filter(|s| {
        !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    });
    (platform, version.map(str::to_owned))
}

#[cfg(target_os = "linux")]
fn system() -> (&'static str, Option<String>) {
    use std::io::Read;
    let mut release = String::new();
    if std::fs::File::open("/etc/os-release")
        .and_then(|f| f.take(8192).read_to_string(&mut release))
        .is_err()
    {
        return ("linux", None);
    }
    linux_release(&release)
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
fn system() -> (&'static str, Option<String>) {
    ("unknown", None)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reports_only_known_product_versions() {
        assert_eq!(
            current().version.as_deref(),
            Some(crate::updates::current_build_version())
        );
        assert_eq!(windows_release(10, 0, 19045, true), "10 (19045)");
        assert_eq!(windows_release(10, 0, 26100, true), "11 (26100)");
        assert_ne!(windows_release(10, 0, 26100, false), "11 (26100)");
        assert_eq!(
            linux_release("ID=ubuntu\nVERSION_ID=\"24.04\""),
            ("ubuntu", Some("24.04".into()))
        );
        assert_eq!(
            linux_release("ID=fedora\nVERSION_ID=custom-host"),
            ("fedora", None)
        );
        assert_eq!(linux_release("ID=other"), ("linux", None));
    }
}
