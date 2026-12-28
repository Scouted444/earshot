//! Bluetooth: which buds are paired, whether they're connected, and what they broadcast.
use crate::util::*;
use earshot_core::*;
use std::sync::{Arc, Mutex};
use windows::core::{Result, GUID, PCWSTR};
use windows::Devices::{Bluetooth::Advertisement::*, Radios::*};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::DataReader;
use windows::Win32::{Devices::{Bluetooth::*, DeviceAndDriverInstallation::*, Properties::*}, Foundation::CloseHandle};

#[derive(Clone, Debug, PartialEq)]
pub struct Device { pub name: String, pub addr: u64, pub pid: u16, pub container: GUID, pub linked: bool }

pub fn radio_on() -> bool {
    unsafe {
        let p = BLUETOOTH_FIND_RADIO_PARAMS { dwSize: size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32 };
        let mut h = Default::default();
        match BluetoothFindFirstRadio(&p, &mut h) { Ok(f) => { let _ = CloseHandle(h); let _ = BluetoothFindRadioClose(f); true } Err(_) => false }
    }
}

/// Name and link state, or None if Windows no longer has it paired.
fn info(addr: u64) -> Option<(String, bool)> {
    unsafe {
        let mut b = BLUETOOTH_DEVICE_INFO { dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32, ..Default::default() };
        b.Address.Anonymous.ullLong = addr;
        if BluetoothGetDeviceInfo(None, &mut b) != 0 || !(b.fRemembered.as_bool() || b.fAuthenticated.as_bool()) { return None; }
        let n = b.szName.iter().position(|&c| c == 0).unwrap_or(b.szName.len());
        Some((String::from_utf16_lossy(&b.szName[..n]), b.fConnected.as_bool()))
    }
}
pub fn linked(addr: u64) -> bool { info(addr).is_some_and(|x| x.1) }

/// Paired Apple audio devices. Windows writes the maker and model into each device id, so
/// renaming the buds doesn't hide them.
pub fn paired() -> Vec<Device> {
    let mut out: Vec<Device> = vec![];
    unsafe {
        let en = wide("BTHENUM");
        let Ok(set) = SetupDiGetClassDevsW(None, PCWSTR(en.as_ptr()), None, DIGCF_ALLCLASSES) else { return out };
        let mut d = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        let mut i = 0;
        while SetupDiEnumDeviceInfo(set, i, &mut d).is_ok() {
            i += 1;
            let mut id = [0u16; 512];
            if SetupDiGetDeviceInstanceIdW(set, &d, Some(&mut id), None).is_err() { continue; }
            let id = String::from_utf16_lossy(&id[..id.iter().position(|&c| c == 0).unwrap_or(0)]);
            if !id.to_ascii_uppercase().contains("{0000110B-") { continue; } // plays audio
            let Some((APPLE, pid, addr)) = parse_instance_id(&id) else { continue };
            if !(0x2000..=0x20FF).contains(&pid) || out.iter().any(|x| x.addr == addr) { continue; }
            let Some((name, linked)) = info(addr) else { continue };
            let (mut raw, mut ty) = ([0u8; 16], DEVPROPTYPE::default());
            let container = if SetupDiGetDevicePropertyW(set, &d, &DEVPKEY_Device_ContainerId, &mut ty, Some(&mut raw), None, 0).is_ok() && ty == DEVPROP_TYPE_GUID { std::ptr::read_unaligned(raw.as_ptr() as *const GUID) } else { GUID::zeroed() };
            out.push(Device { name: if name.trim().is_empty() { model(pid).0.into() } else { name }, addr, pid, container, linked });
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
    out
}

/// Ends the whole Bluetooth connection to these buds at once, rather than only its sound part.
/// A new connection made while the old one lingers can take most of a minute to carry sound.
pub fn drop_link(addr: u64) -> bool {
    const DISCONNECT: u32 = 0x0041_000C; // IOCTL_BTH_DISCONNECT_DEVICE
    unsafe {
        let p = BLUETOOTH_FIND_RADIO_PARAMS { dwSize: size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32 };
        let mut h = Default::default(); let mut any = false;
        let Ok(f) = BluetoothFindFirstRadio(&p, &mut h) else { return false };
        loop {
            let mut n = 0u32;
            any |= windows::Win32::System::IO::DeviceIoControl(h, DISCONNECT, Some(&addr as *const u64 as _), 8, None, 0, Some(&mut n), None).is_ok();
            let _ = CloseHandle(h);
            if BluetoothFindNextRadio(f, &mut h).is_err() { break; }
        }
        let _ = BluetoothFindRadioClose(f);
        any
    }
}

const HANDS_FREE: GUID = GUID::from_u128(0x0000111E_0000_1000_8000_00805F9B34FB);
/// Switches Windows' hands-free service on for these buds. That service is what gives them a
/// microphone. True if it's on afterwards.
pub fn hands_free_on(addr: u64) -> bool {
    unsafe {
        let mut b = BLUETOOTH_DEVICE_INFO { dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32, ..Default::default() };
        b.Address.Anonymous.ullLong = addr;
        if BluetoothGetDeviceInfo(None, &mut b) != 0 { return false; }
        let r = BluetoothSetServiceState(None, &b, &HANDS_FREE, BLUETOOTH_SERVICE_ENABLE);
        r == 0 || r == 0x80070057 || r == 87 // "already on" comes back as a bad-parameter error
    }
}

/// Name, maker and driver version of the Bluetooth radio, for the log.
pub fn adapter() -> String {
    let mut out = vec![];
    unsafe {
        let radio = GUID::from_u128(0x0850302a_b344_4fda_9be9_90576b8d46f0);
        let Ok(set) = SetupDiGetClassDevsW(Some(&radio), PCWSTR::null(), None, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE) else { return "unknown".into() };
        let mut d = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() }; let mut i = 0;
        while SetupDiEnumDeviceInfo(set, i, &mut d).is_ok() {
            i += 1;
            let text = |k| { let (mut b, mut t) = ([0u8; 512], DEVPROPTYPE::default()); if SetupDiGetDevicePropertyW(set, &d, k, &mut t, Some(&mut b), None, 0).is_err() { return String::from("?"); } let w: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|c| *c != 0).collect(); String::from_utf16_lossy(&w) };
            let mut n = text(&DEVPKEY_Device_FriendlyName); if n == "?" { n = text(&DEVPKEY_Device_DeviceDesc); }
            out.push(format!("{n}, driver {} by {}", text(&DEVPKEY_Device_DriverVersion), text(&DEVPKEY_Device_DriverProvider)));
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
    if out.is_empty() { "none found".into() } else { out.join("; ") }
}

#[derive(Default)]
pub struct Heard { tracker: Tracker, pub want: Option<u16>, pub last: Option<(Advert, u64, i16)> }

/// Listens for the buds' status broadcasts. Scanning shares the radio with the music, so the
/// engine runs this in short bursts, and passively: it never transmits.
pub struct Scanner { w: BluetoothLEAdvertisementWatcher, pub heard: Arc<Mutex<Heard>>, on: bool }
impl Scanner {
    pub fn new() -> Result<Self> {
        let w = BluetoothLEAdvertisementWatcher::new()?;
        w.SetScanningMode(BluetoothLEScanningMode::Passive)?;
        let heard: Arc<Mutex<Heard>> = Default::default();
        let h = heard.clone();
        w.Received(&TypedEventHandler::new(move |_, a: windows::core::Ref<BluetoothLEAdvertisementReceivedEventArgs>| {
            let a = a.ok()?;
            for m in a.Advertisement()?.ManufacturerData()? {
                if m.CompanyId()? != APPLE { continue; }
                let r = DataReader::FromBuffer(&m.Data()?)?;
                let mut b = vec![0u8; r.UnconsumedBufferLength()? as usize];
                r.ReadBytes(&mut b)?;
                let Some(ad) = parse_advert(&b) else { continue };
                let (rssi, from) = (a.RawSignalStrengthInDBm()?, a.BluetoothAddress()?);
                let mut h = h.lock().unwrap();
                let want = h.want;
                if want.is_some() && h.tracker.accept(now(), from, rssi, ad.pid, want) { h.last = Some((ad, now(), rssi)); }
            }
            Ok(())
        }))?;
        Ok(Self { w, heard, on: false })
    }
    pub fn set(&mut self, on: bool) {
        // Windows can stop the watcher by itself, for example when Bluetooth is switched off.
        let dead = self.on && self.w.Status().map_or(true, |s| s == BluetoothLEAdvertisementWatcherStatus::Aborted || s == BluetoothLEAdvertisementWatcherStatus::Stopped);
        if dead { self.on = false; }
        if on != self.on { self.on = if on { self.w.Start().is_ok() } else { let _ = self.w.Stop(); false }; }
    }
}

/// Turns the Bluetooth radio off and on. Keeps trying to turn it back on if Windows is slow.
pub fn restart_radio() -> Result<()> {
    let _ = Radio::RequestAccessAsync()?.join()?;
    let list = Radio::GetRadiosAsync()?.join()?;
    for r in list.into_iter().filter(|r| r.Kind().is_ok_and(|k| k == RadioKind::Bluetooth) && r.State().is_ok_and(|s| s == RadioState::On)) {
        let off = r.SetStateAsync(RadioState::Off)?.join();
        sleep(1800);
        for _ in 0..6 {
            if r.SetStateAsync(RadioState::On).and_then(|x| x.join()).is_ok_and(|s| s == RadioAccessStatus::Allowed) && r.State().is_ok_and(|s| s == RadioState::On) { break; }
            sleep(1500);
        }
        off?;
    }
    Ok(())
}
