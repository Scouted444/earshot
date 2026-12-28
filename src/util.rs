use windows::core::PWSTR;
use windows::Win32::{Foundation::*, System::{Com::CoTaskMemFree, Registry::*, SystemInformation::{GetLocalTime, GetTickCount64}}};
use windows::core::PCWSTR;

pub fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }
pub fn now() -> u64 { unsafe { GetTickCount64() } }
pub fn sleep(ms: u64) { std::thread::sleep(std::time::Duration::from_millis(ms)) }
pub fn local() -> SYSTEMTIME { unsafe { GetLocalTime() } }
pub unsafe fn take_pwstr(p: PWSTR) -> String { let s = p.to_string().unwrap_or_default(); CoTaskMemFree(Some(p.0 as _)); s }
pub struct CoMem<T>(pub *mut T);
impl<T> Drop for CoMem<T> { fn drop(&mut self) { unsafe { CoTaskMemFree(Some(self.0 as _)) } } }
pub struct Defer<F: FnMut()>(pub F);
impl<F: FnMut()> Drop for Defer<F> { fn drop(&mut self) { (self.0)() } }

pub fn reg_dword(root: HKEY, key: &str, val: &str) -> Option<u32> {
    let (k, v) = (wide(key), wide(val)); let (mut d, mut n) = (0u32, 4u32);
    unsafe { (RegGetValueW(root, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), RRF_RT_REG_DWORD, None, Some(&mut d as *mut _ as _), Some(&mut n)) == ERROR_SUCCESS).then_some(d) }
}
pub fn reg_string(root: HKEY, key: &str, val: &str) -> Option<String> {
    let (k, v) = (wide(key), wide(val)); let mut b = [0u16; 1024]; let mut n = 2048u32;
    unsafe { (RegGetValueW(root, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as _), Some(&mut n)) == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1)])) }
}
pub enum Reg<'a> { Num(u32), Text(&'a str), Gone }
pub fn reg_set(root: HKEY, key: &str, val: &str, x: Reg) -> bool {
    let (k, v) = (wide(key), wide(val));
    unsafe {
        let mut h = HKEY::default();
        if RegCreateKeyExW(root, PCWSTR(k.as_ptr()), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut h, None) != ERROR_SUCCESS { return false; }
        let name = PCWSTR(v.as_ptr());
        let ok = match x {
            Reg::Num(n) => RegSetValueExW(h, name, None, REG_DWORD, Some(&n.to_le_bytes())) == ERROR_SUCCESS,
            Reg::Text(s) => { let b: Vec<u8> = wide(s).iter().flat_map(|c| c.to_le_bytes()).collect(); RegSetValueExW(h, name, None, REG_SZ, Some(&b)) == ERROR_SUCCESS }
            Reg::Gone => { let e = RegDeleteValueW(h, name); e == ERROR_SUCCESS || e == ERROR_FILE_NOT_FOUND }
        };
        let _ = RegCloseKey(h);
        ok
    }
}

/// "Discord" from C:\...\Discord.exe.
pub fn app_name(pid: u32) -> Option<String> {
    let stem = std::path::Path::new(&app_path(pid)?).file_stem()?.to_string_lossy().into_owned();
    Some(match stem.to_ascii_lowercase().as_str() { "chrome" => "Chrome".into(), "msedge" => "Edge".into(), "firefox" => "Firefox".into(), "ms-teams" => "Teams".into(), "svchost" => "Windows".into(), _ => stem })
}
pub fn app_path(pid: u32) -> Option<String> {
    use windows::Win32::System::Threading::*;
    if pid == 0 { return None; }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut b = [0u16; 1024]; let mut n = b.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n).is_ok(); let _ = CloseHandle(h);
        ok.then(|| String::from_utf16_lossy(&b[..n as usize]))
    }
}

/// Windows 11 tucks new tray icons behind the arrow. This moves ours onto the taskbar, which is
/// the same as switching it on under Settings, Taskbar, Other system tray icons.
pub fn pin_tray_icon() -> bool {
    let root = wide(r"Control Panel\NotifyIconSettings");
    let me = std::env::current_exe().unwrap_or_default().to_string_lossy().to_lowercase();
    let mut done = false;
    unsafe {
        let mut h = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(root.as_ptr()), None, KEY_READ, &mut h) != ERROR_SUCCESS { return false; }
        for i in 0.. {
            let mut b = [0u16; 256]; let mut n = b.len() as u32;
            if RegEnumKeyExW(h, i, Some(PWSTR(b.as_mut_ptr())), &mut n, None, None, None, None) != ERROR_SUCCESS { break; }
            let key = format!(r"Control Panel\NotifyIconSettings\{}", String::from_utf16_lossy(&b[..n as usize]));
            if reg_string(HKEY_CURRENT_USER, &key, "ExecutablePath").is_some_and(|p| p.to_lowercase() == me) { done |= reg_set(HKEY_CURRENT_USER, &key, "IsPromoted", Reg::Num(1)); }
        }
        let _ = RegCloseKey(h);
    }
    done
}
