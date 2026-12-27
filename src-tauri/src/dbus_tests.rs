//! Linux D-Bus compatibility and peer credential checks for the blocking Tauri plugins.
//! These fixtures do not contact the desktop bus or the system account database.
use zbus5::{
    message::{Flags, Header},
    zvariant::{LE, ObjectPath, Value, serialized::Context, to_bytes},
};

#[test]
fn header_extensions_preserve_known_fields_and_flags() {
    check_header(false, 0);
    check_header(true, 0);
    check_header(true, 0x80);
}

#[test]
fn unknown_flag_preserves_known_flags() {
    check_header(false, 0x80);
}

fn check_header(extra_field: bool, extra_flag: u8) {
    // The extra field sits between PATH and MEMBER. The decoder must consume
    // the entire variant and resume at the next known field.
    let mut fields = vec![(1u8, Value::from(ObjectPath::try_from("/example").unwrap()))];
    if extra_field {
        fields.push((42, Value::from("optional")));
    }
    fields.push((3, Value::from("Read")));
    let flags = Flags::NoAutoStart as u8 | extra_flag;
    let wire = to_bytes(
        Context::new_dbus(LE, 0),
        &(b'l', 1u8, flags, 1u8, 0u32, 1u32, fields),
    )
    .unwrap();
    let (header, used): (Header<'_>, _) = wire.deserialize().unwrap();
    assert_eq!(used, wire.len());
    assert_eq!(header.primary().flags().bits(), Flags::NoAutoStart as u8);
    assert_eq!(header.path().unwrap().as_str(), "/example");
    assert_eq!(header.member().unwrap().as_str(), "Read");
}

#[test]
fn known_header_fields_still_require_their_declared_types() {
    let fields = vec![(3u8, Value::from(42u32))];
    let wire = to_bytes(
        Context::new_dbus(LE, 0),
        &(b'l', 1u8, 0u8, 1u8, 0u32, 1u32, fields),
    )
    .unwrap();
    assert!(wire.deserialize::<Header<'_>>().is_err());
}

// Exercise the private vendor helper without exposing a new zbus API.
#[path = "../../vendor/zbus-5/src/connection/socket/unix/peer_name.rs"]
mod peer_name;

#[test]
fn peer_name_requires_a_successful_lookup_of_the_supplied_record() {
    // SAFETY: libc::passwd contains integer fields and nullable raw pointers.
    let mut record: libc::passwd = unsafe { std::mem::zeroed() };
    let mut bytes = *b"x\xffuser\0tail";
    record.pw_name = bytes[1..].as_mut_ptr().cast();
    let found = peer_name::from_lookup(0, &record, &record, &bytes).unwrap();
    assert_eq!(found.to_bytes(), b"\xffuser");
    assert!(peer_name::from_lookup(libc::ERANGE, &record, &record, &bytes).is_none());
    assert!(peer_name::from_lookup(0, &record, std::ptr::null(), &bytes).is_none());
    let other = record;
    assert!(peer_name::from_lookup(0, &record, &other, &bytes).is_none());
}

#[test]
fn peer_name_must_be_terminated_inside_the_lookup_buffer() {
    // SAFETY: all fields are integers or nullable raw pointers.
    let mut record: libc::passwd = unsafe { std::mem::zeroed() };
    let mut bytes = *b"ab\0";
    assert!(peer_name::from_lookup(0, &record, &record, &bytes).is_none());
    record.pw_name = bytes[1..].as_mut_ptr().cast();
    for invalid in [&bytes[2..], &bytes[..1], &bytes[..2]] {
        assert!(peer_name::from_lookup(0, &record, &record, invalid).is_none());
    }
    record.pw_name = bytes[2..].as_mut_ptr().cast();
    assert!(peer_name::from_lookup(0, &record, &record, &bytes).is_none());
}
