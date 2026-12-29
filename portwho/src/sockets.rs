//! Lists all TCP and UDP sockets with the process that owns them.

use std::ffi::c_void;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

const AF_INET: u32 = 2;
const AF_INET6: u32 = 23;

#[link(name = "iphlpapi")]
extern "system" {
    fn GetExtendedTcpTable(table: *mut c_void, size: *mut u32, sort: i32, family: u32, class: i32, reserved: u32) -> u32;
    fn GetExtendedUdpTable(table: *mut c_void, size: *mut u32, sort: i32, family: u32, class: i32, reserved: u32) -> u32;
}

pub struct Socket {
    pub protocol: &'static str,
    pub local: SocketAddr,
    pub state: &'static str,
    pub pid: u32,
}

impl Socket {
    /// Whether this socket, rather than a mere connection, occupies the port.
    pub fn holds_port(&self) -> bool {
        matches!(self.state, "listening" | "open" | "bound")
    }
}

pub fn all() -> io::Result<Vec<Socket>> {
    let mut sockets = Vec::new();
    for (tcp, family) in [(true, AF_INET), (true, AF_INET6), (false, AF_INET), (false, AF_INET6)] {
        let table = read_table(tcp, family)?;
        let v6 = family == AF_INET6;
        // Row layouts in u32 units: length, local port, state, PID.
        let (length, port, state, pid) = match (tcp, v6) {
            (true, false) => (6, 2, Some(0), 5),
            (true, true) => (14, 5, Some(12), 13),
            (false, false) => (3, 1, None, 2),
            (false, true) => (7, 5, None, 6),
        };
        let count = table.first().map_or(0, |&n| n as usize);
        for row in table[1.min(table.len())..].chunks_exact(length).take(count) {
            let ip = if v6 {
                let mut bytes = [0; 16];
                for (target, part) in bytes.chunks_mut(4).zip(row) {
                    target.copy_from_slice(&part.to_ne_bytes());
                }
                IpAddr::from(Ipv6Addr::from(bytes))
            } else {
                IpAddr::from(Ipv4Addr::from(row[port - 1].to_ne_bytes()))
            };
            sockets.push(Socket {
                protocol: if tcp { "TCP" } else { "UDP" },
                local: SocketAddr::new(ip, u16::from_be(row[port] as u16)),
                state: state.map_or("open", |i| state_name(row[i])),
                pid: row[pid],
            });
        }
    }
    Ok(sockets)
}

fn read_table(tcp: bool, family: u32) -> io::Result<Vec<u32>> {
    const TCP_TABLE_OWNER_PID_ALL: i32 = 5;
    const UDP_TABLE_OWNER_PID: i32 = 1;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    let mut table = vec![0u32; 4096];
    // The table can grow between two calls, so try a few times.
    for _ in 0..10 {
        let mut size = size_of_val(&table[..]) as u32;
        let pointer = table.as_mut_ptr().cast();
        // SAFETY: `size` is the size of the buffer in bytes.
        let error = unsafe {
            if tcp {
                GetExtendedTcpTable(pointer, &mut size, 0, family, TCP_TABLE_OWNER_PID_ALL, 0)
            } else {
                GetExtendedUdpTable(pointer, &mut size, 0, family, UDP_TABLE_OWNER_PID, 0)
            }
        };
        match error {
            0 => return Ok(table),
            ERROR_INSUFFICIENT_BUFFER => table = vec![0; size as usize / 4 + 1024],
            _ => return Err(io::Error::from_raw_os_error(error as i32)),
        }
    }
    Err(io::Error::other("the list keeps changing"))
}

fn state_name(state: u32) -> &'static str {
    match state {
        1 => "bound",
        2 => "listening",
        3 | 4 => "being set up",
        5 => "established",
        11 => "in TIME_WAIT (closed, cleared by Windows within minutes)",
        _ => "closing",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, UdpSocket};

    #[test]
    fn finds_own_sockets() {
        let v4 = TcpListener::bind("127.0.0.1:0").unwrap();
        let v6 = TcpListener::bind("[::1]:0").unwrap();
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let sockets = all().unwrap();
        for (protocol, address) in [
            ("TCP", v4.local_addr().unwrap()),
            ("TCP", v6.local_addr().unwrap()),
            ("UDP", udp.local_addr().unwrap()),
        ] {
            let found = sockets.iter().find(|s| s.protocol == protocol && s.local == address).unwrap();
            assert_eq!(found.pid, std::process::id());
            assert!(found.holds_port());
        }
    }
}
