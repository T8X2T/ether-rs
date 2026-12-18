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
use embassy_time::{Duration, Instant};
use esp_println::println;

const DHCP_SERVER_PORT: u16 = 67;
const DHCP_CLIENT_PORT: u16 = 68;
const DHCP_MAGIC_COOKIE: [u8; 4] = [99, 130, 83, 99];

const DHCP_MSG_DISCOVER: u8 = 1;
const DHCP_MSG_OFFER: u8 = 2;
const DHCP_MSG_REQUEST: u8 = 3;
const DHCP_MSG_ACK: u8 = 5;
const DHCP_MSG_NAK: u8 = 6;

const OPT_SUBNET_MASK: u8 = 1;
const OPT_ROUTER: u8 = 3;
const OPT_DNS: u8 = 6;
const OPT_REQUESTED_IP: u8 = 50;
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
    expires_at: Option<Instant>,
}

struct LeasePool {
    entries: [LeaseEntry; LEASE_POOL_COUNT],
}

impl LeasePool {
    const fn new() -> Self {
        Self {
            entries: [LeaseEntry {
                mac: [0u8; 6],
                expires_at: None,
            }; LEASE_POOL_COUNT],
        }
    }

    fn expire_stale(&mut self, now: Instant) {
        let mut changed = false;
        for e in self.entries.iter_mut() {
            if let Some(exp) = e.expires_at
                && now >= exp
            {
                e.expires_at = None;
                changed = true;
            }
        }
        if changed {
            self.publish_count();
        }
    }

    fn slot_for_ip(ip: Ipv4Addr) -> Option<usize> {
        let ap = AP_IP.octets();
        let oct = ip.octets();
        if oct[0] == ap[0] && oct[1] == ap[1] && oct[2] == ap[2] && oct[3] >= LEASE_POOL_START {
            let slot = (oct[3] - LEASE_POOL_START) as usize;
            if slot < LEASE_POOL_COUNT {
                return Some(slot);
            }
        }
        None
    }

    fn find_mac(&self, mac: [u8; 6]) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| e.expires_at.is_some() && e.mac == mac)
    }

    /// Soft-offers an IP on DISCOVER without committing a lease or evicting live clients.
    fn offer_for(&mut self, mac: [u8; 6], req_ip: Option<Ipv4Addr>, now: Instant) -> Option<Ipv4Addr> {
        self.expire_stale(now);
        if let Some(slot) = self.find_mac(mac) {
            return Some(Self::ip_for_slot(slot));
        }
        if let Some(ip) = req_ip
            && let Some(slot) = Self::slot_for_ip(ip)
            && self.entries[slot].expires_at.is_none()
        {
            return Some(ip);
        }
        self.entries
            .iter()
            .position(|e| e.expires_at.is_none())
            .map(Self::ip_for_slot)
    }

    /// Commits or renews a lease on REQUEST; returns `None` (for DHCPNAK) if unavailable/conflicting.
    fn commit_request(
        &mut self,
        mac: [u8; 6],
        req_ip: Option<Ipv4Addr>,
        now: Instant,
    ) -> Option<Ipv4Addr> {
        self.expire_stale(now);
        let exp = now + Duration::from_secs(LEASE_TIME_SECS as u64);
        if let Some(owned) = self.find_mac(mac) {
            if let Some(ip) = req_ip {
                let slot = Self::slot_for_ip(ip)?;
                if slot != owned {
                    if self.entries[slot].expires_at.is_some() {
                        return None;
                    }
                    self.entries[owned].expires_at = None;
                    self.entries[slot] = LeaseEntry {
                        mac,
                        expires_at: Some(exp),
                    };
                    self.publish_count();
                    return Some(ip);
                }
            }
            self.entries[owned].expires_at = Some(exp);
            self.publish_count();
            return Some(Self::ip_for_slot(owned));
        }

        let slot = if let Some(ip) = req_ip {
            let s = Self::slot_for_ip(ip)?;
            if self.entries[s].expires_at.is_some() {
                return None;
            }
            s
        } else {
            self.entries.iter().position(|e| e.expires_at.is_none())?
        };

        self.entries[slot] = LeaseEntry {
            mac,
            expires_at: Some(exp),
        };
        self.publish_count();
        Some(Self::ip_for_slot(slot))
    }

    fn publish_count(&self) {
        let count = self.entries.iter().filter(|e| e.expires_at.is_some()).count() as u8;
        ACTIVE_DHCP_LEASES.store(count, Ordering::Relaxed);
    }

    const fn ip_for_slot(slot: usize) -> Ipv4Addr {
        let oct = AP_IP.octets();
        Ipv4Addr::new(oct[0], oct[1], oct[2], LEASE_POOL_START + slot as u8)
    }
}

fn parse_dhcp_request(pkt: &[u8]) -> Option<(u8, Option<Ipv4Addr>)> {
    if pkt.len() < 240 || pkt[0] != 1 || pkt[236..240] != DHCP_MAGIC_COOKIE {
        return None;
    }
    let ciaddr = Ipv4Addr::new(pkt[12], pkt[13], pkt[14], pkt[15]);
    let ciaddr_opt = (!ciaddr.is_unspecified()).then_some(ciaddr);
    let mut msg_type = None;
    let mut opt50 = None;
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
            msg_type = Some(pkt[data_start]);
        } else if opt == OPT_REQUESTED_IP && len == 4 {
            opt50 = Some(Ipv4Addr::new(
                pkt[data_start],
                pkt[data_start + 1],
                pkt[data_start + 2],
                pkt[data_start + 3],
            ));
        }
        i = data_start + len;
    }
    msg_type.map(|t| (t, opt50.or(ciaddr_opt)))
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
    if reply_type != DHCP_MSG_NAK {
        push_opt(OPT_LEASE_TIME, &LEASE_TIME_SECS.to_be_bytes());
        push_opt(OPT_SUBNET_MASK, &[255, 255, 255, 0]);
        push_opt(OPT_ROUTER, &AP_IP.octets());
        push_opt(OPT_DNS, &AP_IP.octets());
    }
    out[pos] = OPT_END;
    pos += 1;
    pos.max(300)
}

/// Runs the SoftAP DHCPv4 server forever (cancelled via `select` when SoftAP stops).
pub async fn run_dhcp_server(stack: Stack<'_>) {
    ACTIVE_DHCP_LEASES.store(0, Ordering::Relaxed);

    let mut scratch = crate::sys::staging::WIFI_DHCP_SCRATCH.lock().await;
    let (rx_buf, rest) = scratch.split_at_mut(DHCP_BUF_LEN);
    let (tx_buf, rest) = rest.split_at_mut(DHCP_BUF_LEN);
    let (pkt_buf, reply_buf) = rest.split_at_mut(DHCP_BUF_LEN);
    let mut rx_meta = [PacketMetadata::EMPTY; 1];
    let mut tx_meta = [PacketMetadata::EMPTY; 1];
    let mut pool = LeasePool::new();

    let mut socket = UdpSocket::new(stack, &mut rx_meta, rx_buf, &mut tx_meta, tx_buf);
    if let Err(e) = socket.bind(DHCP_SERVER_PORT) {
        println!("[dhcp] bind :67 failed: {:?}", e);
        return;
    }

    let bcast = IpEndpoint::new(Ipv4Addr::BROADCAST.into(), DHCP_CLIENT_PORT);

    loop {
        let Ok((n, _src)) = socket.recv_from(pkt_buf).await else {
            continue;
        };
        let Some((msg_type, req_ip)) = parse_dhcp_request(&pkt_buf[..n]) else {
            continue;
        };
        let mut mac = [0u8; 6];
        mac.copy_from_slice(&pkt_buf[28..34]);
        let now = Instant::now();
        let (reply_type, ip) = match msg_type {
            DHCP_MSG_DISCOVER => match pool.offer_for(mac, req_ip, now) {
                Some(ip) => (DHCP_MSG_OFFER, ip),
                None => continue,
            },
            DHCP_MSG_REQUEST => match pool.commit_request(mac, req_ip, now) {
                Some(ip) => (DHCP_MSG_ACK, ip),
                None => (DHCP_MSG_NAK, Ipv4Addr::UNSPECIFIED),
            },
            _ => continue,
        };
        let Some(reply_arr) = reply_buf.first_chunk_mut::<DHCP_BUF_LEN>() else {
            continue;
        };
        let reply_len = build_dhcp_reply(&pkt_buf[..n], reply_type, ip, reply_arr);
        let _ = socket.send_to(&reply_arr[..reply_len], bcast).await;
    }
}
