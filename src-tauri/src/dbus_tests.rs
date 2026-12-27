//! D-Bus header compatibility for the blocking Tauri plugins (RUSTSEC-2026-0724).
//! Only serialize typed headers in memory. No connection to the desktop bus is needed.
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
