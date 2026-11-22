use heapless::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuId {
    Root,
    SubGhz,
    Infrared,
    Nfc,
    Wifi,
    Ble,
    UsbHid,
    Files,
    Config,
}

impl MenuId {
    pub const fn title(self) -> &'static str {
        match self {
            Self::Root => "BRUCE // ETHER-RS",
            Self::SubGhz => "Sub-GHz",
            Self::Infrared => "Infrared",
            Self::Nfc => "RFID / NFC",
            Self::Wifi => "Wi-Fi",
            Self::Ble => "BLE",
            Self::UsbHid => "USB HID",
            Self::Files => "Files (SD)",
            Self::Config => "Config / Info",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    OpenSubmenu(MenuId),
    SubGhzRead,
    SubGhzFreqAnalyzer,
    SubGhzSaved,
    SubGhzManualTx,
    IrRead,
    IrTvBGone,
    IrSaved,
    NfcReadTag,
    NfcMifareDump,
    NfcSaved,
    WifiScanAps,
    BleScan,
    BleAdvert,
    UsbRunScript,
    FilesSubghz,
    FilesInfrared,
    FilesNfc,
    FilesScripts,
    ConfigBatteryPmic,
    ConfigLedBrightness,
    ConfigDeviceInfo,
    ConfigDeepSleep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OptionItem {
    pub label: &'static str,
    pub action: MenuAction,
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

pub fn build_menu(id: MenuId) -> OptionList<8> {
    let mut list = OptionList::new(id.title());
    match id {
        MenuId::Root => {
            list.push("Sub-GHz", MenuAction::OpenSubmenu(MenuId::SubGhz))
                .push("Infrared", MenuAction::OpenSubmenu(MenuId::Infrared))
                .push("RFID / NFC", MenuAction::OpenSubmenu(MenuId::Nfc))
                .push("Wi-Fi", MenuAction::OpenSubmenu(MenuId::Wifi))
                .push("BLE", MenuAction::OpenSubmenu(MenuId::Ble))
                .push("USB HID", MenuAction::OpenSubmenu(MenuId::UsbHid))
                .push("Files (SD)", MenuAction::OpenSubmenu(MenuId::Files))
                .push("Config / Info", MenuAction::OpenSubmenu(MenuId::Config));
        }
        MenuId::SubGhz => {
            list.push("Read / Sniff", MenuAction::SubGhzRead)
                .push("Freq Analyzer", MenuAction::SubGhzFreqAnalyzer)
                .push("Saved .sub", MenuAction::SubGhzSaved)
                .push("Manual TX", MenuAction::SubGhzManualTx);
        }
        MenuId::Infrared => {
            list.push("Read IR", MenuAction::IrRead)
                .push("TV-B-Gone", MenuAction::IrTvBGone)
                .push("Saved .ir", MenuAction::IrSaved);
        }
        MenuId::Nfc => {
            list.push("Read Tag", MenuAction::NfcReadTag)
                .push("MIFARE Dump", MenuAction::NfcMifareDump)
                .push("Saved .nfc", MenuAction::NfcSaved);
        }
        MenuId::Wifi => {
            list.push("Scan APs", MenuAction::WifiScanAps);
        }
        MenuId::Ble => {
            list.push("BLE Scan", MenuAction::BleScan)
                .push("BLE Advert", MenuAction::BleAdvert);
        }
        MenuId::UsbHid => {
            list.push("Run /scripts/*.txt", MenuAction::UsbRunScript);
        }
        MenuId::Files => {
            list.push("Browse /subghz", MenuAction::FilesSubghz)
                .push("Browse /infrared", MenuAction::FilesInfrared)
                .push("Browse /nfc", MenuAction::FilesNfc)
                .push("Browse /scripts", MenuAction::FilesScripts);
        }
        MenuId::Config => {
            list.push("Battery & PMIC", MenuAction::ConfigBatteryPmic)
                .push("LED Brightness", MenuAction::ConfigLedBrightness)
                .push("Device Info", MenuAction::ConfigDeviceInfo)
                .push("Deep Sleep", MenuAction::ConfigDeepSleep);
        }
    }
    list
}

pub struct MenuNavigator {
    pub current: MenuId,
    pub list: OptionList<8>,
    pub selected: usize,
    pub stack: Vec<(MenuId, usize), 4>,
}

impl MenuNavigator {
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

    pub fn selected_item(&self) -> OptionItem {
        let idx = self.selected.min(self.list.items.len().saturating_sub(1));
        self.list.items[idx]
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
    fn option_list_builder_and_navigator() {
        let mut nav = MenuNavigator::new();
        assert_eq!(nav.current, MenuId::Root);
        assert_eq!(nav.list.as_slice().len(), 8);

        nav.move_by(-1);
        assert_eq!(nav.selected_item().label, "Config / Info");

        nav.enter_submenu(MenuId::Config);
        assert_eq!(nav.current, MenuId::Config);
        assert_eq!(nav.selected, 0);
        assert_eq!(nav.selected_item().label, "Battery & PMIC");

        nav.move_by(1);
        assert_eq!(nav.selected_item().label, "LED Brightness");

        assert!(nav.pop());
        assert_eq!(nav.current, MenuId::Root);
        assert_eq!(nav.selected, 7);

        let wifi = build_menu(MenuId::Wifi);
        assert_eq!(wifi.as_slice().len(), 1);
        assert_eq!(wifi.as_slice()[0].label, "Scan APs");
        assert_eq!(wifi.as_slice()[0].action, MenuAction::WifiScanAps);

        let ble = build_menu(MenuId::Ble);
        assert_eq!(ble.as_slice().len(), 2);
        assert_eq!(ble.as_slice()[0].label, "BLE Scan");
        assert_eq!(ble.as_slice()[1].label, "BLE Advert");

        let usb = build_menu(MenuId::UsbHid);
        assert_eq!(usb.as_slice().len(), 1);
        assert_eq!(usb.as_slice()[0].label, "Run /scripts/*.txt");
        assert_eq!(usb.as_slice()[0].action, MenuAction::UsbRunScript);
        assert!(!nav.pop());
    }
}
