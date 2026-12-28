#![windows_subsystem = "windows"]
#![allow(unsafe_op_in_unsafe_fn, non_snake_case, clippy::too_many_arguments)]
//! Earshot: keeps AirPods connected and in good shape on Windows.
mod audio; mod bt; mod engine; mod gfx; mod install; mod power; mod ui; mod util;
use std::sync::{mpsc, Arc, Mutex};
use windows::core::w;
use windows::Win32::{Foundation::*, System::{Com::*, Threading::{CreateMutexW, WaitForSingleObject}}, UI::{Shell::SetCurrentProcessExplicitAppUserModelID, WindowsAndMessaging::*}};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The administrator copy: does its one job and leaves.
    let want = |k: &str| args.iter().find_map(|a| a.strip_prefix(k)).map(|v| v == "on");
    let (awake, codec) = (want("--keep-awake="), want("--plain-codec="));
    if awake.is_some() || codec.is_some() { let a = awake.map_or(0, power::apply); let c = codec.map_or(0, power::apply_codec); std::process::exit(if a != 0 { a } else { c }); }
    if let Some(a) = args.iter().find_map(|a| a.strip_prefix("--hands-free=")) { std::process::exit(match u64::from_str_radix(a, 16) { Ok(a) if a != 0 && a >> 48 == 0 && bt::hands_free_on(a) => 0, _ => 1 }); }
    unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE); let _ = SetCurrentProcessExplicitAppUserModelID(w!("Scouted444.Earshot")); }
    // The download is one file. Named "Setup" it installs; anywhere else it just runs.
    let name = std::env::current_exe().ok().and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_lowercase())).unwrap_or_default();
    if let Some(job) = install::job(&args, &name) { std::process::exit(install::run(job, args.iter().any(|a| a == "--silent"))); }
    #[cfg(feature = "demo")]
    if let Some(d) = args.iter().find_map(|a| a.strip_prefix("--shots=")) { if let Err(e) = ui::shots(d) { let _ = std::fs::write(format!("{d}/error.txt"), format!("{e:?}")); } return; }
    #[cfg(feature = "demo")]
    if let Some(f) = args.iter().find_map(|a| a.strip_prefix("--hold-test=")) { audio::hold_test(f); return; }
    let quiet = args.iter().any(|a| a == "--background");
    unsafe {
        let one = CreateMutexW(None, true, w!("Local\\EarshotRunning"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // A copy in a different place is a newer download: close the old one and carry on.
            let old = FindWindowW(w!("EarshotMain"), None).unwrap_or_default(); let mut pid = 0u32;
            if !old.is_invalid() { GetWindowThreadProcessId(old, Some(&mut pid)); }
            let me = std::env::current_exe().unwrap_or_default().to_string_lossy().to_lowercase();
            let replaced = !quiet && util::app_path(pid).is_some_and(|p| p.to_lowercase() != me) && {
                let _ = PostMessageW(Some(old), WM_CLOSE, WPARAM(0), LPARAM(0));
                one.as_ref().is_ok_and(|m| { let r = WaitForSingleObject(*m, 6_000); r == WAIT_OBJECT_0 || r == WAIT_ABANDONED })
            };
            if !replaced {
            if !quiet { if let Ok(h) = FindWindowW(w!("EarshotMain"), None) { let _ = AllowSetForegroundWindow(ASFW_ANY); let _ = PostMessageW(Some(h), ui::SHOW, WPARAM(0), LPARAM(0)); } }
            return;
            }
        }
        let (tx, rx) = mpsc::channel(); let shared = Arc::new(Mutex::new(engine::Snapshot::default()));
        let (s2, t2) = (shared.clone(), tx.clone());
        let r = ui::run(shared, tx, quiet, move |h| { let id = h.0 as isize; 
            #[cfg(feature = "demo")]
            if args.iter().any(|a| a == "--demo") { std::thread::spawn(move || engine::pretend(id, s2, rx)); return; }
            std::thread::spawn(move || engine::run(id, s2, t2, rx)); });
        if let Err(e) = r { let m = util::wide(&format!("Earshot couldn\u{2019}t start.\n\n{}", e.message())); MessageBoxW(None, windows::core::PCWSTR(m.as_ptr()), w!("Earshot"), MB_ICONERROR); }
    }
}
