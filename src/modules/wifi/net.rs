//! `embassy-net` SoftAP and STA network stack foundation over `esp-wifi 0.15`.
//!
//! Uses a single statically allocated `StackResources<NET_SOCKET_COUNT>` (4 sockets)
//! so AP/STA sessions can start, run, and tear down cleanly without leaking `esp-wifi`
//! resources or bloating internal DRAM heap.

use alloc::string::String as AllocString;
use core::net::Ipv4Addr;
use embassy_net::{Config as NetConfig, Ipv4Cidr, Runner, Stack, StackResources, StaticConfigV4};
use esp_hal::peripherals::WIFI;
use esp_wifi::{
    EspWifiController,
    wifi::{
        AccessPointConfiguration, AuthMethod, ClientConfiguration, Configuration, WifiController,
        WifiDevice, WifiError,
    },
};
use static_cell::StaticCell;

/// Conservative socket count for internal DRAM (e.g. DHCP + DNS + HTTP + control).
pub const NET_SOCKET_COUNT: usize = 4;

/// Default SoftAP gateway/DNS IPv4 address (`192.168.4.1/24`), matching Bruce firmware.
pub const AP_IP: Ipv4Addr = Ipv4Addr::new(192, 168, 4, 1);

/// Reusable static `embassy-net` socket resource table initialized once in `wifi_task`.
pub static WIFI_NET_RESOURCES: StaticCell<StackResources<NET_SOCKET_COUNT>> = StaticCell::new();

/// Active Wi-Fi operating mode reported by `wifi_task`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum WifiMode {
    Idle,
    Sniffer,
    Ap,
    Sta,
}

/// Active `embassy-net` session owning the `esp-wifi` controller, stack handle, and runner.
///
/// Dropping or calling `stop()` tears down `esp-wifi` cleanly so `wifi_task` can switch
/// modes without leaking interfaces or panicking.
pub struct WifiNetSession<'d> {
    pub controller: WifiController<'d>,
    #[allow(dead_code)]
    pub stack: Stack<'d>,
    pub runner: Runner<'d, WifiDevice<'d>>,
}

impl<'d> WifiNetSession<'d> {
    /// Starts SoftAP mode (`192.168.4.1/24`) with an `embassy-net` IPv4 stack.
    pub async fn start_ap(
        init: &'d EspWifiController<'d>,
        wifi: WIFI<'d>,
        resources: &'d mut StackResources<NET_SOCKET_COUNT>,
        seed: u64,
        ssid: &str,
        password: &str,
        channel: u8,
    ) -> Result<Self, WifiError> {
        let (mut controller, interfaces) = esp_wifi::wifi::new(init, wifi)?;
        let auth_method = if password.is_empty() {
            AuthMethod::None
        } else {
            AuthMethod::WPA2Personal
        };
        let ap_cfg = AccessPointConfiguration {
            ssid: AllocString::from(ssid),
            password: AllocString::from(password),
            channel: channel.clamp(1, 13),
            auth_method,
            ..Default::default()
        };
        controller.set_configuration(&Configuration::AccessPoint(ap_cfg))?;
        esp_println::println!(
            "[wifi] start SoftAP (internal_free={} B)",
            esp_alloc::HEAP.free_caps(esp_alloc::MemoryCapability::Internal.into())
        );
        controller.start_async().await?;

        let net_cfg = NetConfig::ipv4_static(StaticConfigV4 {
            address: Ipv4Cidr::new(AP_IP, 24),
            gateway: Some(AP_IP),
            dns_servers: Default::default(),
        });
        let (stack, runner) = embassy_net::new(interfaces.ap, net_cfg, resources, seed);

        Ok(Self {
            controller,
            stack,
            runner,
        })
    }

    /// Starts STA mode with DHCPv4 over `embassy-net` and initiates connection to `(ssid, password)`.
    pub async fn start_sta(
        init: &'d EspWifiController<'d>,
        wifi: WIFI<'d>,
        resources: &'d mut StackResources<NET_SOCKET_COUNT>,
        seed: u64,
        ssid: &str,
        password: &str,
    ) -> Result<Self, WifiError> {
        let (mut controller, interfaces) = esp_wifi::wifi::new(init, wifi)?;
        let auth_method = if password.is_empty() {
            AuthMethod::None
        } else {
            AuthMethod::WPA2Personal
        };
        let sta_cfg = ClientConfiguration {
            ssid: AllocString::from(ssid),
            password: AllocString::from(password),
            auth_method,
            ..Default::default()
        };
        controller.set_configuration(&Configuration::Client(sta_cfg))?;
        esp_println::println!(
            "[wifi] start STA (internal_free={} B)",
            esp_alloc::HEAP.free_caps(esp_alloc::MemoryCapability::Internal.into())
        );
        controller.start_async().await?;

        let net_cfg = NetConfig::dhcpv4(Default::default());
        let (stack, runner) = embassy_net::new(interfaces.sta, net_cfg, resources, seed);

        Ok(Self {
            controller,
            stack,
            runner,
        })
    }

    /// Gracefully stops the Wi-Fi controller and releases all `esp-wifi` resources.
    pub async fn stop(mut self) {
        let _ = self.controller.disconnect_async().await;
        let _ = self.controller.stop_async().await;
    }
}
