//! What a host written in an address leads to, as a launch that holds keys judges it.

use core::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// The clouds' metadata services that stand among public and private network numbers.
const METADATA_V4: [Ipv4Addr; 2] = [
    Ipv4Addr::new(100, 100, 100, 200),
    Ipv4Addr::new(168, 63, 129, 16),
];
/// The clouds' metadata services among unique local numbers.
const METADATA_V6: [Ipv6Addr; 6] = [
    Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254),
    Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0023),
    Ipv6Addr::new(0xfd20, 0x00ce, 0, 0, 0, 0, 0, 0x0254),
    Ipv6Addr::new(0xfd00, 0x00c1, 0, 0, 0, 0, 0xa9fe, 0xa9fe),
    Ipv6Addr::new(0xfd00, 0xa9fe, 0xa9fe, 0, 0, 0, 0, 0x0001),
    Ipv6Addr::new(0xfd00, 0x0042, 0, 0, 0, 0, 0, 0x0042),
];

/// Where a written host leads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leads {
    /// A name, which is looked up when it is asked.
    Name,
    /// A public number.
    Public,
    /// A number of this computer or of a private network.
    Near,
    /// Nowhere a key is sent: a name with a dot at its end, a number not written as four
    /// decimal parts or standing for another one, or one no server is at.
    Nowhere,
}

/// Where a host leads. Inputs: the host as written, without brackets, and whether it stood in
/// brackets. Output: the judgement.
pub fn leads(host: &str, bracketed: bool) -> Leads {
    let number = if bracketed {
        host.parse().map(IpAddr::V6)
    } else if host.ends_with('.') {
        return Leads::Nowhere;
    } else if number_like(host) {
        host.parse().map(IpAddr::V4)
    } else {
        return Leads::Name;
    };
    number.map_or(Leads::Nowhere, number_leads)
}

/// Whether a host is read as a number: its last part is digits, or hex after `0x`.
fn number_like(host: &str) -> bool {
    let last = host.rsplit('.').next().unwrap_or_default();
    let digits = !last.is_empty() && last.bytes().all(|byte| byte.is_ascii_digit());
    let hex = last.strip_prefix("0x").or_else(|| last.strip_prefix("0X"));
    digits || hex.is_some_and(|rest| rest.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn kept_if(kept: bool, leads: Leads) -> Leads {
    match kept {
        true => leads,
        false => Leads::Nowhere,
    }
}

fn number_leads(address: IpAddr) -> Leads {
    match address {
        _ if address.is_loopback() => Leads::Near,
        IpAddr::V4(ip) => {
            let [first, second, third, _] = ip.octets();
            let shared = first == 100 && (64..128).contains(&second);
            let metadata = METADATA_V4.contains(&ip);
            if ip.is_private() || shared {
                return kept_if(!metadata, Leads::Near);
            }
            let special = first == 0
                || first >= 224
                || (first == 192 && second == 0 && third == 0)
                || (first == 198 && (second & 0xfe) == 18)
                || ip.is_link_local()
                || ip.is_documentation();
            kept_if(!special && !metadata, Leads::Public)
        }
        IpAddr::V6(ip) if ip.is_unique_local() => kept_if(!METADATA_V6.contains(&ip), Leads::Near),
        IpAddr::V6(ip) => {
            let [first, second, ..] = ip.segments();
            let carries_v4 = first == 0x2002 || (first == 0x2001 && second == 0);
            let documentation = first == 0x2001 && second == 0x0db8;
            let global = first & 0xe000 == 0x2000;
            kept_if(global && !carries_v4 && !documentation, Leads::Public)
        }
    }
}
