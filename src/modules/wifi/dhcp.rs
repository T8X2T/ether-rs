//! Minimal zero-heap DHCPv4 server for SoftAP (`192.168.4.1/24`) over `embassy_net`.
//!
//! Listens on UDP port 67 and assigns leases from `192.168.4.2..=192.168.4.10`
//! supporting `DISCOVER -> OFFER` and `REQUEST -> ACK`.

use super::net::AP_IP;
use core::{
    net::Ipv4Addr,
    sync::atomic::{AtomicU8, Ordering},
};
use embassy_net::{
    IpEndpoint, Stack,
    udp::{PacketMetadata, UdpSocket},
};
use esp_println::println;

const DHCP_SERVER_PORT: u16 = 67;
const DHCP_CLIENT_PORT: u16 = 68;
const DHCP_MAGIC_COOKIE: [u8; 4] = [99, 130, 83, 99];

const DHCP_MSG_DISCOVER: u8 = 1;
const DHCP_MSG_OFFER: u8 = 2;
const DHCP_MSG_REQUEST: u8 = 3;
const DHCP_MSG_ACK: u8 = 5;

const OPT_SUBNET_MASK: u8 = 1;
const OPT_ROUTER: u8 = 3;
const OPT_DNS: u8 = 6;
const OPT_LEASE_TIME: u8 = 51;
const OPT_MSG_TYPE: u8 = 53;
const OPT_SERVER_ID: u8 = 54;
const OPT_END: u8 = 255;

const LEASE_POOL_START: u8 = 2;
const LEASE_POOL_COUNT: usize = 9; // 192.168.4.2 ..= 192.168.4.10
const LEASE_TIME_SECS: u32 = 3600;
const DHCP_BUF_LEN: usize = 576;

pub static ACTIVE_DHCP_LEASES: AtomicU8 = AtomicU8::new(0);

#[derive(Clone, Copy)]
struct LeaseEntry {
    mac: [u8; 6],
    used: bool,
}

struct LeasePool {
    entries: [LeaseEntry; LEASE_POOL_COUNT],
    next_evict: usize,
}

impl LeasePool {
    const fn new() -> Self {
        Self {
            entries: [LeaseEntry {
                mac: [0u8; 6],
                used: false,
            }; LEASE_POOL_COUNT],
            next_evict: 0,
        }
    }

    fn assign(&mut self, mac: [u8; 6]) -> Ipv4Addr {
        for (i, e) in self.entries.iter().enumerate() {
            if e.used && e.mac == mac {
                return Self::ip_for_slot(i);
            }
        }
        for (i, e) in self.entries.iter_mut().enumerate() {
            if !e.used {
                e.mac = mac;
                e.used = true;
                self.publish_count();
                return Self::ip_for_slot(i);
            }
        }
        let slot = self.next_evict % LEASE_POOL_COUNT;
        self.next_evict = self.next_evict.wrapping_add(1);
        self.entries[slot] = LeaseEntry { mac, used: true };
        self.publish_count();
        Self::ip_for_slot(slot)
    }

    fn publish_count(&self) {
        let count = self.entries.iter().filter(|e| e.used).count() as u8;
        ACTIVE_DHCP_LEASES.store(count, Ordering::Relaxed);
    }

    const fn ip_for_slot(slot: usize) -> Ipv4Addr {
        let oct = AP_IP.octets();
        Ipv4Addr::new(oct[0], oct[1], oct[2], LEASE_POOL_START + slot as u8)
    }
}

fn parse_dhcp_msg_type(pkt: &[u8]) -> Option<u8> {
    if pkt.len() < 240 || pkt[0] != 1 || pkt[236..240] != DHCP_MAGIC_COOKIE {
        return None;
    }
    let mut i = 240;
    while i < pkt.len() {
        let opt = pkt[i];
        if opt == 0 {
            i += 1;
            continue;
        }
        if opt == OPT_END {
            break;
        }
        if i + 1 >= pkt.len() {
            break;
        }
        let len = pkt[i + 1] as usize;
        let data_start = i + 2;
        if data_start + len > pkt.len() {
            break;
        }
        if opt == OPT_MSG_TYPE && len == 1 {
            return Some(pkt[data_start]);
        }
        i = data_start + len;
    }
    None
}

fn build_dhcp_reply(
    req: &[u8],
    reply_type: u8,
    offered_ip: Ipv4Addr,
    out: &mut [u8; DHCP_BUF_LEN],
) -> usize {
    out.fill(0);
    // BOOTP reply header
    out[0] = 2; // BOOTREPLY
    out[1] = 1; // Ethernet
    out[2] = 6; // MAC len
    out[4..8].copy_from_slice(&req[4..8]); // xid
    out[10..12].copy_from_slice(&[0x80, 0x00]); // Broadcast flag
    out[16..20].copy_from_slice(&offered_ip.octets()); // yiaddr
    out[20..24].copy_from_slice(&AP_IP.octets()); // siaddr
    out[28..44].copy_from_slice(&req[28..44]); // chaddr
    out[236..240].copy_from_slice(&DHCP_MAGIC_COOKIE);

    let mut pos = 240;
    let mut push_opt = |code: u8, data: &[u8]| {
        if pos + 2 + data.len() < DHCP_BUF_LEN {
            out[pos] = code;
            out[pos + 1] = data.len() as u8;
            out[pos + 2..pos + 2 + data.len()].copy_from_slice(data);
            pos += 2 + data.len();
        }
    };

    push_opt(OPT_MSG_TYPE, &[reply_type]);
    push_opt(OPT_SERVER_ID, &AP_IP.octets());
    push_opt(OPT_LEASE_TIME, &LEASE_TIME_SECS.to_be_bytes());
    push_opt(OPT_SUBNET_MASK, &[255, 255, 255, 0]);
    push_opt(OPT_ROUTER, &AP_IP.octets());
    push_opt(OPT_DNS, &AP_IP.octets());
    out[pos] = OPT_END;
    pos += 1;
    pos.max(300)
}

/// Runs the SoftAP DHCPv4 server forever (cancelled via `select` when SoftAP stops).
pub async fn run_dhcp_server(stack: Stack<'_>) {
    ACTIVE_DHCP_LEASES.store(0, Ordering::Relaxed);

    let mut rx_meta = [PacketMetadata::EMPTY; 1];
    let mut rx_buf = [0u8; DHCP_BUF_LEN];
    let mut tx_meta = [PacketMetadata::EMPTY; 1];
    let mut tx_buf = [0u8; DHCP_BUF_LEN];
    let mut pkt_buf = [0u8; DHCP_BUF_LEN];
    let mut reply_buf = [0u8; DHCP_BUF_LEN];
    let mut pool = LeasePool::new();

    let mut socket = UdpSocket::new(stack, &mut rx_meta, &mut rx_buf, &mut tx_meta, &mut tx_buf);
    if let Err(e) = socket.bind(DHCP_SERVER_PORT) {
        println!("[dhcp] bind :67 failed: {:?}", e);
        return;
    }

    let bcast = IpEndpoint::new(Ipv4Addr::BROADCAST.into(), DHCP_CLIENT_PORT);

    loop {
        let Ok((n, _src)) = socket.recv_from(&mut pkt_buf).await else {
            continue;
        };
        let Some(msg_type) = parse_dhcp_msg_type(&pkt_buf[..n]) else {
            continue;
        };
        let reply_type = match msg_type {
            DHCP_MSG_DISCOVER => DHCP_MSG_OFFER,
            DHCP_MSG_REQUEST => DHCP_MSG_ACK,
            _ => continue,
        };
        let mut mac = [0u8; 6];
        mac.copy_from_slice(&pkt_buf[28..34]);
        let ip = pool.assign(mac);
        let reply_len = build_dhcp_reply(&pkt_buf[..n], reply_type, ip, &mut reply_buf);
        let _ = socket.send_to(&reply_buf[..reply_len], bcast).await;
    }
}
