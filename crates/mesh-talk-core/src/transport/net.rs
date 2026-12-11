//! Compatibility exports for Mesh Talk networking.

pub(crate) use mesh_connect::net::canonical_peer_ip;
#[cfg(windows)]
pub(crate) use mesh_connect::net::send_discovery_multicast;
pub use mesh_connect::net::{
    DISCOVERY_MULTICAST_GROUP, bind_dual_stack_listener, discovery_socket, ipv4_interface_addrs,
    join_discovery_group_all_ifaces, routed_ipv6_socket, set_tcp_keepalive,
};

/// The signed-announce discovery port.
pub const DEFAULT_DISCOVERY_PORT: u16 = 47474;

/// The managed post office's dedicated routed discovery port.
pub const POST_OFFICE_DISCOVERY_PORT: u16 = 47478;

/// Read a file range without relying on the handle's current position.
pub(crate) fn read_file_at(
    file: &std::fs::File,
    offset: u64,
    bytes: &mut [u8],
) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt as _;
        file.read_exact_at(bytes, offset)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt as _;
        let mut offset = offset;
        let mut bytes = bytes;
        while !bytes.is_empty() {
            match file.seek_read(bytes, offset) {
                Ok(0) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                Ok(read) => {
                    offset += read as u64;
                    bytes = &mut bytes[read..];
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}
