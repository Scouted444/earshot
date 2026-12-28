//! The one fix that needs administrator rights: stop Windows cutting power to the Bluetooth
//! radio. Everything changed is written down first so turning it off puts it back.
use crate::util::*;
use windows::core::{w, Result, BSTR, GUID, PCWSTR};
use windows::Win32::{
    Devices::DeviceAndDriverInstallation::*, Foundation::*,
    System::{Com::*, Power::*, Registry::*, Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE}, Threading::*, Variant::*, Wmi::*},
    UI::{Shell::*, WindowsAndMessaging::SW_HIDE},
};

const KEY: &str = r"SOFTWARE\Earshot";
const USB: GUID = GUID::from_u128(0x2a737441_1930_4402_8d77_b2bebba308a3);
const SUSPEND: GUID = GUID::from_u128(0x48e6b7a6_50f5_4782_a5d4_53b8f07b43d7);
const RADIO: GUID = GUID::from_u128(0x0850302a_b344_4fda_9be9_90576b8d46f0);

fn scheme() -> Option<GUID> {
    unsafe {
        let mut p = std::ptr::null_mut();
        if PowerGetActiveScheme(None, &mut p) != ERROR_SUCCESS || p.is_null() { return None; }
        let g = *p; let _ = LocalFree(Some(HLOCAL(p as _))); Some(g)
    }
}
fn read(s: &GUID) -> (Option<u32>, Option<u32>) {
    unsafe {
        let (mut a, mut d) = (0, 0);
        let ac = PowerReadACValueIndex(None, Some(s), Some(&USB), Some(&SUSPEND), &mut a) == ERROR_SUCCESS;
        let dc = WIN32_ERROR(PowerReadDCValueIndex(None, Some(s), Some(&USB), Some(&SUSPEND), &mut d) as _) == ERROR_SUCCESS;
        (ac.then_some(a), dc.then_some(d))
    }
}
fn write(s: &GUID, ac: Option<u32>, dc: Option<u32>) -> bool {
    unsafe {
        let mut ok = true;
        if let Some(v) = ac { ok &= PowerWriteACValueIndex(None, s, Some(&USB), Some(&SUSPEND), v) == ERROR_SUCCESS; }
        if let Some(v) = dc { ok &= WIN32_ERROR(PowerWriteDCValueIndex(None, s, Some(&USB), Some(&SUSPEND), v) as _) == ERROR_SUCCESS; }
        ok && PowerSetActiveScheme(None, Some(s)) == ERROR_SUCCESS
    }
}
fn radios() -> Vec<String> {
    let mut out = vec![];
    unsafe {
        let Ok(set) = SetupDiGetClassDevsW(Some(&RADIO), PCWSTR::null(), None, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE) else { return out };
        let mut d = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        let mut i = 0;
        while SetupDiEnumDeviceInfo(set, i, &mut d).is_ok() {
            i += 1; let mut b = [0u16; 512];
            if SetupDiGetDeviceInstanceIdW(set, &d, Some(&mut b), None).is_ok() { out.push(String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(0)]).to_ascii_uppercase()); }
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
    out
}

/// Sets "Allow the computer to turn off this device" on each radio. Returns the ones it changed.
fn device_power(names: &[String], allow: bool) -> Result<Vec<String>> {
    let mut changed = vec![];
    unsafe {
        let loc: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
        let e = BSTR::new();
        let svc = loc.ConnectServer(&BSTR::from("root\\wmi"), &e, &e, &e, 0, &e, None)?;
        CoSetProxyBlanket(&svc, RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE, PCWSTR::null(), RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE, None, EOAC_NONE)?;
        let rows = svc.ExecQuery(&BSTR::from("WQL"), &BSTR::from("SELECT * FROM MSPower_DeviceEnable"), WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY, None)?;
        loop {
            let (mut row, mut n) = ([None], 0);
            let hr = rows.Next(8_000, &mut row, &mut n);
            let Some(o) = row[0].take().filter(|_| hr.is_ok() && n == 1) else { break };
            let mut v = VARIANT::default();
            o.Get(w!("InstanceName"), 0, &mut v, None, None)?;
            let inst = BSTR::try_from(&v).map(|b| String::from_utf16_lossy(&b)).unwrap_or_default().to_ascii_uppercase();
            if !names.iter().any(|n| !n.is_empty() && inst.starts_with(n.as_str())) { continue; }
            let mut cur = VARIANT::default();
            o.Get(w!("Enable"), 0, &mut cur, None, None)?;
            if bool::try_from(&cur).unwrap_or(allow) == allow { continue; }
            o.Put(w!("Enable"), 0, &VARIANT::from(allow), 0)?;
            if svc.PutInstance(&o, WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_UPDATE_ONLY.0), None, None).is_ok() { changed.push(names.iter().find(|n| inst.starts_with(n.as_str())).unwrap().clone()); }
        }
    }
    Ok(changed)
}

const CODEC: &str = r"SYSTEM\CurrentControlSet\Services\BthA2dp\Parameters";
/// True when Windows is set to send plain SBC sound instead of AAC.
pub fn plain_codec() -> bool { reg_dword(HKEY_LOCAL_MACHINE, CODEC, "BluetoothAacEnable") == Some(0) }
/// Some Bluetooth adapters can't keep AAC in step with AirPods and the sound breaks up or stops.
/// Runs in the administrator copy; takes effect after the PC restarts.
pub fn apply_codec(plain: bool) -> i32 {
    let hk = HKEY_LOCAL_MACHINE;
    if plain {
        if reg_dword(hk, KEY, "PlainCodec") != Some(1) {
            let was = reg_dword(hk, CODEC, "BluetoothAacEnable");
            if !reg_set(hk, KEY, "AacBefore", was.map_or(Reg::Gone, Reg::Num)) || !reg_set(hk, KEY, "PlainCodec", Reg::Num(1)) { return 2; }
        }
        if reg_set(hk, CODEC, "BluetoothAacEnable", Reg::Num(0)) { 0 } else { 2 }
    } else {
        let was = reg_dword(hk, KEY, "AacBefore").filter(|v| *v != 0);
        let ok = reg_set(hk, CODEC, "BluetoothAacEnable", was.map_or(Reg::Gone, Reg::Num));
        for n in ["AacBefore", "PlainCodec"] { reg_set(hk, KEY, n, Reg::Gone); }
        if ok { 0 } else { 2 }
    }
}

/// True if this app has changed the power settings and not put them back.
pub fn changed() -> bool { reg_dword(HKEY_LOCAL_MACHINE, KEY, "KeepAwake") == Some(1) || reg_dword(HKEY_LOCAL_MACHINE, KEY, "PlainCodec") == Some(1) }

/// True while the fix is in place, including after a switch of power plan.
pub fn awake() -> bool {
    if reg_dword(HKEY_LOCAL_MACHINE, KEY, "KeepAwake") != Some(1) { return false; }
    let Some(s) = scheme() else { return true };
    let (a, d) = read(&s);
    a.unwrap_or(0) == 0 && d.unwrap_or(0) == 0
}

/// Runs in the short-lived administrator copy of the app.
pub fn apply(on: bool) -> i32 {
    unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
    let hk = HKEY_LOCAL_MACHINE;
    if on {
        let mut any = false;
        if let Some(s) = scheme() {
            let (a, d) = read(&s);
            let had = reg_dword(hk, KEY, "KeepAwake") == Some(1) && reg_string(hk, KEY, "Plan").as_deref() == Some(&format!("{s:?}"));
            if !had {
                let mut ok = reg_set(hk, KEY, "Plan", Reg::Text(&format!("{s:?}")));
                for (n, v) in [("PluggedIn", a), ("OnBattery", d)] { ok &= reg_set(hk, KEY, n, v.map_or(Reg::Gone, Reg::Num)); }
                if !ok { return 2; }
            }
            any |= write(&s, a.map(|_| 0), d.map(|_| 0));
        }
        if let Ok(c) = device_power(&radios(), false) {
            any |= !c.is_empty();
            if !c.is_empty() { reg_set(hk, KEY, "Radio", Reg::Text(&c.join("|"))); }
        }
        if !any { return 3; }
        if reg_set(hk, KEY, "KeepAwake", Reg::Num(1)) { 0 } else { 2 }
    } else {
        if let Some(p) = reg_string(hk, KEY, "Plan") {
            let current = scheme();
            if let Ok(s) = GUID::try_from(p.as_str()) { write(&s, reg_dword(hk, KEY, "PluggedIn"), reg_dword(hk, KEY, "OnBattery")); }
            if let Some(c) = current { unsafe { let _ = PowerSetActiveScheme(None, Some(&c)); } }
        }
        if let Some(r) = reg_string(hk, KEY, "Radio") { let _ = device_power(&r.split('|').map(String::from).collect::<Vec<_>>(), true); }
        for n in ["Plan", "PluggedIn", "OnBattery", "Radio", "KeepAwake"] { reg_set(hk, KEY, n, Reg::Gone); }
        0
    }
}

/// Starts an administrator copy (Windows shows its permission prompt) and waits. False if declined or failed.
pub fn request(job: &str) -> bool {
    unsafe {
        let Ok(exe) = std::env::current_exe() else { return false };
        let (file, args) = (wide(&exe.to_string_lossy()), wide(job));
        let mut s = SHELLEXECUTEINFOW { cbSize: size_of::<SHELLEXECUTEINFOW>() as u32, fMask: SEE_MASK_NOCLOSEPROCESS, lpVerb: w!("runas"), lpFile: PCWSTR(file.as_ptr()), lpParameters: PCWSTR(args.as_ptr()), nShow: SW_HIDE.0, ..Default::default() };
        if ShellExecuteExW(&mut s).is_err() || s.hProcess.is_invalid() { return false; }
        WaitForSingleObject(s.hProcess, 60_000);
        let mut code = 1u32; let _ = GetExitCodeProcess(s.hProcess, &mut code); let _ = CloseHandle(s.hProcess);
        code == 0
    }
}
