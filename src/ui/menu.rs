use crate::storage::flipper_fs::{DEFAULT_FAVORITES, FavoriteTool};
use heapless::Vec;

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuId {
    Root,
    QuickLaunch,
    SubGhz,
    Infrared,
    Nfc,
    Wifi,
    Ble,
    UsbHid,
    Files,
    Audio,
    External,
    Scripts,
    Config,
}

impl MenuId {
    pub const fn title(self) -> &'static str {
        match self {
            Self::Root => "ETHER-RS // FULL",
            Self::QuickLaunch => "Quick Launch",
            Self::SubGhz => "Sub-GHz (CC1101)",
            Self::Infrared => "Infrared (RMT)",
            Self::Nfc => "RFID / NFC (PN532)",
            Self::Wifi => "Wi-Fi",
            Self::Ble => "BLE",
            Self::UsbHid => "USB HID",
            Self::Files => "Files (SD)",
            Self::Audio => "Audio (I2S / PDM)",
            Self::External => "External / RF 2.4G",
            Self::Scripts => "Scripts (.js/.bjs)",
            Self::Config => "Config / Info",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    OpenSubmenu(MenuId),
    SubGhzRead,
    SubGhzFreqAnalyzer,
    SubGhzWaterfall,
    SubGhzCustomTx,
    SubGhzCycleFreq,
    SubGhzSaved,
    IrRead,
    IrTvBGone,
    IrUniversal,
    IrCyclePins,
    IrSaved,
    NfcReadTag,
    NfcMifareDump,
    NfcEmvRead,
    NfcSrixRead,
    NfcWriteNdefUrl,
    NfcWriteNdefText,
    NfcSaved,
    WifiScanAps,
    WifiToggleHopMode,
    WifiWebUi,
    WifiEvilPortal,
    WifiEditApConfig,
    WifiStaConnect,
    WifiBeaconSpam,
    WifiPcapCapture,
    WifiMonitor,
    WifiProbeSniffer,
    WifiWardriving,
    #[allow(dead_code)]
    WifiDeauthSelected,
    BleScan,
    BleTrackerDetector,
    BleAdvertIBeacon,
    BleAdvertSwiftPair,
    BleAdvertApple,
    BleAdvertFastPair,
    BleAdvertSamsung,
    UsbRunScript,
    UsbQuickTest,
    UsbRemote,
    UsbMsc,
    FilesRoot,
    FilesSubghz,
    FilesInfrared,
    FilesNfc,
    FilesScripts,
    FilesAudio,
    FilesSdInfo,
    AudioRtttlPlayer,
    AudioMicRecorder,
    AudioSpectrum,
    Nrf24Scanner,
    Nrf24Sniffer,
    ExtGps,
    ExtSensors,
    ExtI2cScan,
    ExtCan,
    ScriptsBrowse,
    ScriptRunBuiltin(u8),
    ConfigBatteryPmic,
    ConfigDisplayBrightness,
    ConfigTheme,
    ConfigRotation,
    ConfigScreenTimeout,
    ConfigBootApp,
    ConfigKeymap,
    ConfigVolume,
    ConfigOtgBoost,
    ConfigLedColor,
    ConfigLedBrightness,
    ConfigUsbStorage,
    ConfigSerialCli,
    ConfigDeviceInfo,
    ConfigDeepSleep,
    ConfigPowerOff,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OptionItem {
    pub label: &'static str,
    pub action: MenuAction,
    #[allow(dead_code)]
    pub enabled: bool,
}

pub struct OptionList<const N: usize> {
    pub title: &'static str,
    pub items: Vec<OptionItem, N>,
}

impl<const N: usize> OptionList<N> {
    pub const fn new(title: &'static str) -> Self {
        Self {
            title,
            items: Vec::new(),
        }
    }

    pub fn push(&mut self, label: &'static str, action: MenuAction) -> &mut Self {
        let _ = self.items.push(OptionItem {
            label,
            action,
            enabled: true,
        });
        self
    }

    pub fn as_slice(&self) -> &[OptionItem] {
        &self.items
    }
}

pub fn build_menu(id: MenuId) -> OptionList<16> {
    let mut list = OptionList::new(id.title());
    match id {
        MenuId::Root => {
            // Page 1 (8 flagship tiles — 4x2 grid, labels strictly <= 64 px inner width)
            #[cfg(feature = "has-wifi")]
            list.push("Wi-Fi", MenuAction::OpenSubmenu(MenuId::Wifi));
            #[cfg(feature = "has-ble")]
            list.push("BLE", MenuAction::OpenSubmenu(MenuId::Ble));
            #[cfg(feature = "has-cc1101")]
            list.push("Sub-GHz", MenuAction::OpenSubmenu(MenuId::SubGhz));
            #[cfg(feature = "has-usb")]
            list.push("BadUSB", MenuAction::OpenSubmenu(MenuId::UsbHid));
            #[cfg(feature = "has-ir")]
            list.push("Infrared", MenuAction::OpenSubmenu(MenuId::Infrared));
            #[cfg(feature = "has-pn532")]
            list.push("NFC/RFID", MenuAction::OpenSubmenu(MenuId::Nfc));
            list.push("Scripts", MenuAction::OpenSubmenu(MenuId::Scripts));
            #[cfg(feature = "has-battery-gauge")]
            list.push("Power", MenuAction::ConfigBatteryPmic);

            // Page 2 (remaining 6 root categories; LED shortcuts live in Config)
            list.push("Quick", MenuAction::OpenSubmenu(MenuId::QuickLaunch));
            #[cfg(feature = "has-sd")]
            list.push("Files", MenuAction::OpenSubmenu(MenuId::Files));
            #[cfg(all(feature = "has-usb", feature = "has-sd"))]
            list.push("USB Disk", MenuAction::UsbMsc);
            #[cfg(feature = "has-audio")]
            list.push("Audio", MenuAction::OpenSubmenu(MenuId::Audio));
            #[cfg(any(
                feature = "has-nrf24",
                feature = "has-gps",
                feature = "has-grove-sensors"
            ))]
            list.push("External", MenuAction::OpenSubmenu(MenuId::External));
            list.push("Config", MenuAction::OpenSubmenu(MenuId::Config));
        }
        MenuId::QuickLaunch => {
            return build_quick_launch_menu(&DEFAULT_FAVORITES);
        }
        MenuId::SubGhz => {
            #[cfg(feature = "has-cc1101")]
            list.push("Read / Sniff", MenuAction::SubGhzRead)
                .push("Freq Analyzer", MenuAction::SubGhzFreqAnalyzer)
                .push("Spectrum Waterfall", MenuAction::SubGhzWaterfall)
                .push("Custom TX Builder", MenuAction::SubGhzCustomTx)
                .push("Cycle Freq", MenuAction::SubGhzCycleFreq);
            #[cfg(all(feature = "has-cc1101", feature = "has-sd"))]
            list.push("Saved .sub Files", MenuAction::SubGhzSaved);
        }
        MenuId::Infrared => {
            #[cfg(feature = "has-ir")]
            list.push("Read IR", MenuAction::IrRead)
                .push("TV-B-Gone", MenuAction::IrTvBGone)
                .push("Universal Remotes", MenuAction::IrUniversal)
                .push("IR Pins (Grove)", MenuAction::IrCyclePins);
            #[cfg(all(feature = "has-ir", feature = "has-sd"))]
            list.push("Saved .ir Files", MenuAction::IrSaved);
        }
        MenuId::Nfc => {
            #[cfg(feature = "has-pn532")]
            list.push("Read Tag", MenuAction::NfcReadTag)
                .push("MIFARE / NTAG Dump", MenuAction::NfcMifareDump)
                .push("EMV Card Reader", MenuAction::NfcEmvRead)
                .push("SRIX4K / ST25TB", MenuAction::NfcSrixRead)
                .push("Write NDEF URL", MenuAction::NfcWriteNdefUrl)
                .push("Write NDEF Text", MenuAction::NfcWriteNdefText);
            #[cfg(all(feature = "has-pn532", feature = "has-sd"))]
            list.push("Saved .nfc Files", MenuAction::NfcSaved);
        }
        MenuId::Wifi => {
            #[cfg(feature = "has-wifi")]
            list.push("Scan APs", MenuAction::WifiScanAps)
                .push("Hop Mode: All / 1-6-11", MenuAction::WifiToggleHopMode)
                .push("WebUI (SoftAP)", MenuAction::WifiWebUi)
                .push("Evil Portal", MenuAction::WifiEvilPortal)
                .push("Beacon Spam", MenuAction::WifiBeaconSpam)
                .push("PCAP Capture", MenuAction::WifiPcapCapture)
                .push("Channel / Jam Mon", MenuAction::WifiMonitor)
                .push("Probe Sniffer", MenuAction::WifiProbeSniffer);
            #[cfg(all(feature = "has-wifi", feature = "has-gps", feature = "has-sd"))]
            list.push("Wardriving (WiGLE)", MenuAction::WifiWardriving);
            #[cfg(feature = "has-wifi")]
            list.push("Edit SoftAP Config", MenuAction::WifiEditApConfig)
                .push("Wi-Fi STA Connect", MenuAction::WifiStaConnect);
        }
        MenuId::Ble => {
            #[cfg(feature = "has-ble")]
            list.push("BLE Scan", MenuAction::BleScan)
                .push("Advert: iBeacon", MenuAction::BleAdvertIBeacon)
                .push("Advert: SwiftPair", MenuAction::BleAdvertSwiftPair)
                .push("Advert: Apple", MenuAction::BleAdvertApple)
                .push("Advert: FastPair", MenuAction::BleAdvertFastPair)
                .push("Advert: Samsung", MenuAction::BleAdvertSamsung)
                .push("Tracker Detector", MenuAction::BleTrackerDetector);
        }
        MenuId::UsbHid => {
            #[cfg(feature = "has-usb")]
            list.push("Run /scripts/*.txt", MenuAction::UsbRunScript)
                .push("Quick Test Payload", MenuAction::UsbQuickTest)
                .push("Jiggler / Media", MenuAction::UsbRemote)
                .push("USB SD Reader (MSC)", MenuAction::UsbMsc)
                .push("Keymap Layout", MenuAction::ConfigKeymap);
        }
        MenuId::Files => {
            #[cfg(feature = "has-sd")]
            list.push("Browse Root /", MenuAction::FilesRoot)
                .push("Browse /ether/subghz", MenuAction::FilesSubghz)
                .push("Browse /ether/infrared", MenuAction::FilesInfrared)
                .push("Browse /ether/nfc", MenuAction::FilesNfc)
                .push("Browse /ether/scripts", MenuAction::FilesScripts)
                .push("Browse /ether/audio", MenuAction::FilesAudio)
                .push("SD Card Info / Refresh", MenuAction::FilesSdInfo);
        }
        MenuId::Audio => {
            #[cfg(feature = "has-audio")]
            list.push("RTTTL Synth Player", MenuAction::AudioRtttlPlayer)
                .push("PDM Mic Recorder", MenuAction::AudioMicRecorder)
                .push("Mic Spectrum (FFT)", MenuAction::AudioSpectrum);
            #[cfg(all(feature = "has-audio", feature = "has-sd"))]
            list.push("Saved /ether/audio", MenuAction::FilesAudio);
        }
        MenuId::External => {
            #[cfg(feature = "has-nrf24")]
            list.push("nRF24 2.4G Scanner", MenuAction::Nrf24Scanner)
                .push("nRF24 ESB Sniffer", MenuAction::Nrf24Sniffer);
            #[cfg(feature = "has-gps")]
            list.push("GPS NMEA Tracker", MenuAction::ExtGps);
            #[cfg(feature = "has-grove-sensors")]
            list.push("Grove I2C Sensors", MenuAction::ExtSensors)
                .push("I2C Bus Scanner", MenuAction::ExtI2cScan)
                .push("CAN Bus (TWAI)", MenuAction::ExtCan);
        }
        MenuId::Scripts => {
            #[cfg(feature = "has-sd")]
            list.push("Browse /scripts", MenuAction::ScriptsBrowse);
            #[cfg(feature = "has-led")]
            list.push("Demo: LED Rainbow", MenuAction::ScriptRunBuiltin(0));
            #[cfg(feature = "has-ir")]
            list.push("Demo: IR TV Power", MenuAction::ScriptRunBuiltin(1));
            list.push("Demo: Canvas+Input", MenuAction::ScriptRunBuiltin(2));
        }
        MenuId::Config => {
            #[cfg(feature = "has-battery-gauge")]
            list.push("Power Diagnostics", MenuAction::ConfigBatteryPmic);
            list.push("Display Brightness", MenuAction::ConfigDisplayBrightness)
                .push("UI Theme", MenuAction::ConfigTheme)
                .push("Screen Rotation", MenuAction::ConfigRotation)
                .push("Screen Timeout", MenuAction::ConfigScreenTimeout)
                .push("Boot App", MenuAction::ConfigBootApp);
            #[cfg(feature = "has-usb")]
            list.push("Keymap Layout", MenuAction::ConfigKeymap);
            #[cfg(feature = "has-audio")]
            list.push("Audio Volume", MenuAction::ConfigVolume);
            #[cfg(all(feature = "has-usb", feature = "has-battery-gauge"))]
            list.push("USB 5V OTG Boost", MenuAction::ConfigOtgBoost);
            #[cfg(feature = "has-led")]
            list.push("LED Color", MenuAction::ConfigLedColor)
                .push("LED Brightness", MenuAction::ConfigLedBrightness);
            list.push("USB Storage", MenuAction::ConfigUsbStorage)
                .push("Serial CLI", MenuAction::ConfigSerialCli);
            list.push("Device Info & I/O", MenuAction::ConfigDeviceInfo);
            #[cfg(feature = "has-power-hold")]
            list.push("Deep Sleep", MenuAction::ConfigDeepSleep)
                .push("Power Off", MenuAction::ConfigPowerOff);
        }
    }
    list
}

pub fn build_quick_launch_menu(favorites: &[FavoriteTool; 5]) -> OptionList<16> {
    let mut list = OptionList::new(MenuId::QuickLaunch.title());
    for &fav in favorites {
        let action = match fav {
            FavoriteTool::TvBGone => MenuAction::IrTvBGone,
            FavoriteTool::FreqAnalyzer => MenuAction::SubGhzFreqAnalyzer,
            FavoriteTool::WifiScan => MenuAction::WifiScanAps,
            FavoriteTool::NfcRead => MenuAction::NfcReadTag,
            FavoriteTool::PowerDiag => MenuAction::ConfigBatteryPmic,
            FavoriteTool::BleRadar => MenuAction::BleTrackerDetector,
            FavoriteTool::PowerOff => MenuAction::ConfigPowerOff,
        };
        list.push(fav.label(), action);
    }
    list
}

pub struct MenuNavigator {
    pub current: MenuId,
    pub list: OptionList<16>,
    pub selected: usize,
    pub stack: Vec<(MenuId, usize), 4>,
}

impl MenuNavigator {
    pub const fn empty_const() -> Self {
        Self {
            current: MenuId::Root,
            list: OptionList::new(MenuId::Root.title()),
            selected: 0,
            stack: Vec::new(),
        }
    }

    pub fn init_root(&mut self) {
        self.current = MenuId::Root;
        self.list = build_menu(MenuId::Root);
        self.selected = 0;
        self.stack.clear();
    }

    #[cfg_attr(target_arch = "xtensa", allow(dead_code))]
    pub fn new() -> Self {
        Self {
            current: MenuId::Root,
            list: build_menu(MenuId::Root),
            selected: 0,
            stack: Vec::new(),
        }
    }

    pub fn move_by(&mut self, delta: i8) {
        let len = self.list.items.len() as isize;
        if len == 0 {
            return;
        }
        self.selected = (self.selected as isize + delta as isize).rem_euclid(len) as usize;
    }

    pub fn selected_item(&self) -> Option<OptionItem> {
        let idx = self.selected.min(self.list.items.len().saturating_sub(1));
        self.list.items.get(idx).copied()
    }

    pub fn enter_submenu(&mut self, id: MenuId) {
        let _ = self.stack.push((self.current, self.selected));
        self.current = id;
        self.list = build_menu(id);
        self.selected = 0;
    }

    pub fn pop(&mut self) -> bool {
        if let Some((prev_id, prev_sel)) = self.stack.pop() {
            self.current = prev_id;
            self.list = build_menu(prev_id);
            self.selected = prev_sel;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(all(
        feature = "has-cc1101",
        feature = "has-pn532",
        feature = "has-ir",
        feature = "has-sd",
        feature = "has-audio",
        feature = "has-led",
        feature = "has-battery-gauge",
        feature = "has-nrf24",
        feature = "has-gps",
        feature = "has-usb",
        feature = "has-wifi",
        feature = "has-ble",
        feature = "has-power-hold",
        feature = "has-grove-sensors"
    ))]
    fn option_list_builder_and_navigator() {
        let mut nav = MenuNavigator::new();
        assert_eq!(nav.current, MenuId::Root);
        assert_eq!(nav.list.as_slice().len(), 14);
        assert_eq!(nav.selected_item().unwrap().label, "Wi-Fi");

        // Every 4x2 Main Menu card label must strictly fit inside card inner width (72 - 8 = 64 px)
        for item in nav.list.as_slice() {
            let px_w = (item.label.chars().count() as u32) * 6;
            assert!(
                px_w <= 64,
                "Root card label '{}' ({} px) overflows 64 px card inner width",
                item.label,
                px_w
            );
        }

        nav.move_by(-1);
        assert_eq!(nav.selected_item().unwrap().label, "Config");

        nav.enter_submenu(MenuId::Config);
        assert_eq!(nav.current, MenuId::Config);
        assert_eq!(nav.selected, 0);
        assert_eq!(nav.selected_item().unwrap().label, "Power Diagnostics");

        nav.move_by(1);
        assert_eq!(nav.selected_item().unwrap().label, "Display Brightness");
        nav.move_by(1);
        assert_eq!(nav.selected_item().unwrap().label, "UI Theme");
        nav.move_by(1);
        assert_eq!(nav.selected_item().unwrap().label, "Screen Rotation");
        nav.move_by(1);
        assert_eq!(nav.selected_item().unwrap().label, "Screen Timeout");
        nav.move_by(1);
        assert_eq!(nav.selected_item().unwrap().label, "Boot App");
        nav.move_by(1);
        assert_eq!(nav.selected_item().unwrap().label, "Keymap Layout");
        nav.move_by(1);
        assert_eq!(nav.selected_item().unwrap().label, "Audio Volume");
        nav.move_by(1);
        assert_eq!(nav.selected_item().unwrap().label, "USB 5V OTG Boost");
        nav.move_by(1);
        assert_eq!(nav.selected_item().unwrap().label, "LED Color");
        nav.move_by(1);
        assert_eq!(nav.selected_item().unwrap().label, "LED Brightness");
        nav.move_by(1);
        assert_eq!(nav.selected_item().unwrap().label, "USB Storage");
        assert_eq!(
            nav.selected_item().unwrap().action,
            MenuAction::ConfigUsbStorage
        );
        nav.move_by(1);
        assert_eq!(nav.selected_item().unwrap().label, "Serial CLI");
        assert_eq!(
            nav.selected_item().unwrap().action,
            MenuAction::ConfigSerialCli
        );

        assert!(nav.pop());
        assert_eq!(nav.current, MenuId::Root);
        assert_eq!(nav.selected, 13);

        let files = build_menu(MenuId::Files);
        assert_eq!(files.as_slice().len(), 7);
        assert_eq!(files.as_slice()[0].label, "Browse Root /");
        assert_eq!(files.as_slice()[0].action, MenuAction::FilesRoot);
        assert_eq!(files.as_slice()[5].action, MenuAction::FilesAudio);
        assert_eq!(files.as_slice()[6].label, "SD Card Info / Refresh");
        assert_eq!(files.as_slice()[6].action, MenuAction::FilesSdInfo);

        let audio = build_menu(MenuId::Audio);
        assert_eq!(audio.as_slice().len(), 4);
        assert_eq!(audio.as_slice()[0].action, MenuAction::AudioRtttlPlayer);
        assert_eq!(audio.as_slice()[1].action, MenuAction::AudioMicRecorder);
        assert_eq!(audio.as_slice()[2].action, MenuAction::AudioSpectrum);
        assert_eq!(audio.as_slice()[3].action, MenuAction::FilesAudio);

        let rf = build_menu(MenuId::SubGhz);
        assert_eq!(rf.as_slice().len(), 6);
        assert_eq!(rf.as_slice()[2].action, MenuAction::SubGhzWaterfall);
        assert_eq!(rf.as_slice()[3].action, MenuAction::SubGhzCustomTx);
        assert_eq!(rf.as_slice()[4].action, MenuAction::SubGhzCycleFreq);
        assert_eq!(rf.as_slice()[5].action, MenuAction::SubGhzSaved);

        let ir = build_menu(MenuId::Infrared);
        assert_eq!(ir.as_slice().len(), 5);
        assert_eq!(ir.as_slice()[0].action, MenuAction::IrRead);
        assert_eq!(ir.as_slice()[1].action, MenuAction::IrTvBGone);
        assert_eq!(ir.as_slice()[2].action, MenuAction::IrUniversal);
        assert_eq!(ir.as_slice()[3].action, MenuAction::IrCyclePins);
        assert_eq!(ir.as_slice()[4].action, MenuAction::IrSaved);

        let nfc = build_menu(MenuId::Nfc);
        assert_eq!(nfc.as_slice().len(), 7);
        assert_eq!(nfc.as_slice()[0].action, MenuAction::NfcReadTag);
        assert_eq!(nfc.as_slice()[1].action, MenuAction::NfcMifareDump);
        assert_eq!(nfc.as_slice()[2].action, MenuAction::NfcEmvRead);
        assert_eq!(nfc.as_slice()[3].action, MenuAction::NfcSrixRead);
        assert_eq!(nfc.as_slice()[4].action, MenuAction::NfcWriteNdefUrl);
        assert_eq!(nfc.as_slice()[5].action, MenuAction::NfcWriteNdefText);
        assert_eq!(nfc.as_slice()[6].action, MenuAction::NfcSaved);

        let wifi = build_menu(MenuId::Wifi);
        assert_eq!(wifi.as_slice().len(), 11);
        assert_eq!(wifi.as_slice()[0].action, MenuAction::WifiScanAps);
        assert_eq!(wifi.as_slice()[1].action, MenuAction::WifiToggleHopMode);
        assert_eq!(wifi.as_slice()[2].action, MenuAction::WifiWebUi);
        assert_eq!(wifi.as_slice()[3].action, MenuAction::WifiEvilPortal);
        assert_eq!(wifi.as_slice()[4].action, MenuAction::WifiBeaconSpam);
        assert_eq!(wifi.as_slice()[5].action, MenuAction::WifiPcapCapture);
        assert_eq!(wifi.as_slice()[6].action, MenuAction::WifiMonitor);
        assert_eq!(wifi.as_slice()[7].action, MenuAction::WifiProbeSniffer);
        assert_eq!(wifi.as_slice()[8].action, MenuAction::WifiWardriving);
        assert_eq!(wifi.as_slice()[9].action, MenuAction::WifiEditApConfig);
        assert_eq!(wifi.as_slice()[10].action, MenuAction::WifiStaConnect);

        let ble = build_menu(MenuId::Ble);
        assert_eq!(ble.as_slice().len(), 7);
        assert_eq!(ble.as_slice()[0].action, MenuAction::BleScan);
        assert_eq!(ble.as_slice()[1].action, MenuAction::BleAdvertIBeacon);
        assert_eq!(ble.as_slice()[2].action, MenuAction::BleAdvertSwiftPair);
        assert_eq!(ble.as_slice()[3].action, MenuAction::BleAdvertApple);
        assert_eq!(ble.as_slice()[4].action, MenuAction::BleAdvertFastPair);
        assert_eq!(ble.as_slice()[5].action, MenuAction::BleAdvertSamsung);
        assert_eq!(ble.as_slice()[6].action, MenuAction::BleTrackerDetector);

        let usb = build_menu(MenuId::UsbHid);
        assert_eq!(usb.as_slice().len(), 5);
        assert_eq!(usb.as_slice()[0].action, MenuAction::UsbRunScript);
        assert_eq!(usb.as_slice()[1].action, MenuAction::UsbQuickTest);
        assert_eq!(usb.as_slice()[2].action, MenuAction::UsbRemote);
        assert_eq!(usb.as_slice()[3].action, MenuAction::UsbMsc);
        assert_eq!(usb.as_slice()[4].action, MenuAction::ConfigKeymap);

        let ext = build_menu(MenuId::External);
        assert_eq!(ext.as_slice().len(), 6);
        assert_eq!(ext.as_slice()[0].action, MenuAction::Nrf24Scanner);
        assert_eq!(ext.as_slice()[1].action, MenuAction::Nrf24Sniffer);
        assert_eq!(ext.as_slice()[2].action, MenuAction::ExtGps);
        assert_eq!(ext.as_slice()[3].action, MenuAction::ExtSensors);
        assert_eq!(ext.as_slice()[4].action, MenuAction::ExtI2cScan);
        assert_eq!(ext.as_slice()[5].action, MenuAction::ExtCan);

        let scr = build_menu(MenuId::Scripts);
        assert_eq!(scr.as_slice().len(), 4);
        assert_eq!(scr.as_slice()[0].action, MenuAction::ScriptsBrowse);
        assert_eq!(scr.as_slice()[1].action, MenuAction::ScriptRunBuiltin(0));

        assert!(!nav.pop());
    }

    #[test]
    fn root_only_exposes_nonempty_supported_submenus() {
        let root = build_menu(MenuId::Root);
        let root_has = |id| {
            root.as_slice()
                .iter()
                .any(|item| item.action == MenuAction::OpenSubmenu(id))
        };
        let submenus = [
            (MenuId::SubGhz, cfg!(feature = "has-cc1101")),
            (MenuId::Infrared, cfg!(feature = "has-ir")),
            (MenuId::Nfc, cfg!(feature = "has-pn532")),
            (MenuId::Wifi, cfg!(feature = "has-wifi")),
            (MenuId::Ble, cfg!(feature = "has-ble")),
            (MenuId::UsbHid, cfg!(feature = "has-usb")),
            (MenuId::Files, cfg!(feature = "has-sd")),
            (MenuId::Audio, cfg!(feature = "has-audio")),
            (
                MenuId::External,
                cfg!(any(
                    feature = "has-nrf24",
                    feature = "has-gps",
                    feature = "has-grove-sensors"
                )),
            ),
        ];

        for (id, supported) in submenus {
            assert_eq!(root_has(id), supported, "submenu {id:?}");
            if supported {
                assert!(
                    !build_menu(id).as_slice().is_empty(),
                    "supported submenu {id:?} has no actions"
                );
            }
        }
    }

    #[test]
    fn config_menu_contains_power_actions_within_capacity() {
        let cfg = build_menu(MenuId::Config);
        let has_sleep = cfg
            .as_slice()
            .iter()
            .any(|item| item.action == MenuAction::ConfigDeepSleep);
        let has_poweroff = cfg
            .as_slice()
            .iter()
            .any(|item| item.action == MenuAction::ConfigPowerOff);
        assert_eq!(has_sleep, cfg!(feature = "has-power-hold"));
        assert_eq!(has_poweroff, cfg!(feature = "has-power-hold"));
    }
}
