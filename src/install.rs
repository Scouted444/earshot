//! Installing and removing. Everything goes in the person's own profile, so no administrator
//! rights are needed. The same file is the installer, the app and the uninstaller.
use crate::{audio, bt, engine::{folder, record, Settings, RUN}, gfx::*, power, ui::*, util::*};
use earshot_core::Art;
use std::{cell::RefCell, path::{Path, PathBuf}, time::Instant};
use windows::core::{w, Interface, Result, GUID, HSTRING, PCWSTR};
use windows::Win32::{
    Foundation::*, Graphics::Gdi::*, Storage::EnhancedStorage::PKEY_AppUserModel_ID, System::{Com::*, LibraryLoader::GetModuleHandleW, Registry::HKEY_CURRENT_USER, Threading::*},
    UI::{Controls::WM_MOUSELEAVE, HiDpi::*, Input::KeyboardAndMouse::*, Shell::{PropertiesSystem::*, *}, WindowsAndMessaging::*},
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Job { Install, Remove, RemoveNow }
/// What this launch is for, or None to run the app.
pub fn job(args: &[String], name: &str) -> Option<Job> {
    let has = |x: &str| args.iter().any(|a| a == x);
    if has("--uninstall-now") { Some(Job::RemoveNow) } else if has("--uninstall") { Some(Job::Remove) } else if has("--install") || (name.contains("setup") && !has("--portable")) { Some(Job::Install) } else { None }
}

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Earshot";
const VERSION: &str = env!("CARGO_PKG_VERSION");
fn home() -> PathBuf { PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Programs").join("Earshot") }
fn exe() -> PathBuf { home().join("Earshot.exe") }
fn known(id: &GUID) -> Option<PathBuf> { unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok().map(|p| PathBuf::from(take_pwstr(p))) } }
fn links() -> [Option<PathBuf>; 2] { [known(&FOLDERID_Programs).map(|p| p.join("Earshot.lnk")), known(&FOLDERID_Desktop).map(|p| p.join("Earshot.lnk"))] }
fn installed() -> Option<String> { exe().exists().then(|| reg_string(HKEY_CURRENT_USER, KEY, "DisplayVersion")).flatten() }

/// Asks a running copy to close and waits for it, so its file can be replaced.
fn close_running() -> bool {
    unsafe {
        for _ in 0..3 {
            let Ok(h) = FindWindowW(w!("EarshotMain"), None) else { return true };
            let mut pid = 0u32; GetWindowThreadProcessId(h, Some(&mut pid));
            let p = OpenProcess(PROCESS_SYNCHRONIZE, false, pid); let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            if let Ok(p) = p { WaitForSingleObject(p, 6_000); let _ = CloseHandle(p); } else { sleep(1500); }
        }
        FindWindowW(w!("EarshotMain"), None).is_err()
    }
}

fn shortcut(at: &Path) -> Result<()> {
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        l.SetPath(&HSTRING::from(exe().as_path()))?; l.SetWorkingDirectory(&HSTRING::from(home().as_path()))?; l.SetDescription(w!("AirPods battery, microphone and dropout fixes"))?;
        let s: IPropertyStore = l.cast()?; s.SetValue(&PKEY_AppUserModel_ID, &windows::Win32::System::Com::StructuredStorage::PROPVARIANT::from("Scouted444.Earshot"))?; s.Commit()?;
        l.cast::<IPersistFile>()?.Save(&HSTRING::from(at), true)
    }
}

/// Copies the app into place and registers it. The message is what went wrong, in plain words.
fn install(startup: bool, desktop: bool) -> std::result::Result<(), String> {
    let fresh = installed().is_none();
    let me = std::env::current_exe().and_then(std::fs::read).map_err(|e| format!("Couldn\u{2019}t read the installer. {e}"))?;
    if !close_running() { return Err("Earshot is still running. Quit it from the tray icon, then try again.".into()); }
    std::fs::create_dir_all(home()).map_err(|e| format!("Couldn\u{2019}t make the folder. {e}"))?;
    let new = home().join("Earshot.new"); std::fs::write(&new, &me).map_err(|e| format!("Couldn\u{2019}t copy the app. {e}"))?;
    let mut last = None;
    for i in 0..10 { match std::fs::rename(&new, exe()) { Ok(_) => { last = None; break; } Err(e) => { last = Some(e); sleep(200 + i * 100); } } }
    if let Some(e) = last { let _ = std::fs::remove_file(&new); return Err(format!("Couldn\u{2019}t replace the old version. {e}")); }

    let path = exe().display().to_string(); let hk = HKEY_CURRENT_USER;
    let text = |n: &str, v: &str| reg_set(hk, KEY, n, Reg::Text(v)); let num = |n: &str, v: u32| reg_set(hk, KEY, n, Reg::Num(v));
    let ok = text("DisplayName", "Earshot") & text("DisplayVersion", VERSION) & text("Publisher", "Scouted444") & text("DisplayIcon", &path) & text("InstallLocation", &home().display().to_string())
        & text("UninstallString", &format!("\"{path}\" --uninstall")) & text("QuietUninstallString", &format!("\"{path}\" --uninstall --silent")) & text("URLInfoAbout", "https://github.com/Scouted444/earshot")
        & num("EstimatedSize", me.len() as u32 / 1024) & num("NoModify", 1) & num("NoRepair", 1);
    if !ok { return Err("Couldn\u{2019}t add Earshot to the list of installed apps.".into()); }
    let line = format!("\"{path}\" --background"); reg_set(hk, RUN, "Earshot", if startup { Reg::Text(&line) } else { Reg::Gone });
    let [start, desk] = links();
    if let Some(p) = start { shortcut(&p).map_err(|e| format!("Couldn\u{2019}t add the Start menu entry. {}", e.message()))?; }
    if let Some(p) = desk { if desktop { let _ = shortcut(&p); } else { let _ = std::fs::remove_file(p); } }
    // Windows remembers tray icons by file location, so ask for the taskbar spot again after a move.
    if fresh { let mut s = Settings::load(); s.pinned = false; s.store(); }
    Ok(())
}

/// Undoes everything, including the changes made to Windows. Runs from a copy in the temp
/// folder, because a program can't delete its own file.
fn remove(wipe: bool) -> std::result::Result<(), String> {
    if !close_running() { return Err("Earshot is still running. Quit it from the tray icon, then try again.".into()); }
    if !Settings::load().mic { if let Ok(e) = audio::enumerator() { for d in bt::paired() { let _ = audio::set_mic(&audio::endpoints(&e, d.container, d.addr), true); } } }
    if power::changed() && !power::request("--keep-awake=off --plain-codec=off") { return Err("Windows needs permission to put the Bluetooth power setting back. Try again and choose Yes.".into()); }
    let mut last = None;
    for i in 0..12 { match std::fs::remove_file(exe()) { Ok(_) => { last = None; break; } Err(e) if e.kind() == std::io::ErrorKind::NotFound => { last = None; break; } Err(e) => { last = Some(e); sleep(200 + i * 100); } } }
    if let Some(e) = last { return Err(format!("Couldn\u{2019}t delete the app. {e}")); }
    let _ = std::fs::remove_dir(home()); // only goes if it's empty
    for l in links().into_iter().flatten() { let _ = std::fs::remove_file(l); }
    reg_set(HKEY_CURRENT_USER, RUN, "Earshot", Reg::Gone); let k = wide(KEY);
    unsafe { let _ = windows::Win32::System::Registry::RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr())); }
    if wipe { for f in ["settings.txt", "dropouts.csv", "log.txt", "log-older.txt", "codec-changed.txt"] { let _ = std::fs::remove_file(folder().join(f)); } let _ = std::fs::remove_dir(folder()); }
    Ok(())
}

pub fn run(job: Job, silent: bool) -> i32 {
    if job == Job::Remove {
        // Hand over to a temporary copy, then get out of the way: while this one runs, its file can't be deleted.
        let t = std::env::temp_dir().join("Earshot-remove.exe");
        let ok = std::env::current_exe().and_then(std::fs::read).and_then(|b| std::fs::write(&t, b)).and_then(|_| { let mut c = std::process::Command::new(&t); c.arg("--uninstall-now"); if silent { c.arg("--silent"); } c.spawn() });
        return if ok.is_ok() { 0 } else { 1 };
    }
    if silent {
        let kept = reg_string(HKEY_CURRENT_USER, RUN, "Earshot").is_some(); let desk = links()[1].as_ref().is_some_and(|p| p.exists());
        let running = unsafe { FindWindowW(w!("EarshotMain"), None).is_ok() };
        let done = if job == Job::Install { install(kept || installed().is_none(), desk) } else { remove(false) };
        if done.is_ok() && job == Job::Install && running { let _ = std::process::Command::new(exe()).arg("--background").spawn(); }
        if let Err(e) = &done { record(&format!("{job:?} failed: {e}")); }
        return if done.is_ok() { 0 } else { 1 };
    }
    window(job).map_or(1, |_| 0)
}

// ---------------------------------------------------------------- the window

#[derive(Clone, PartialEq)]
enum Step { Ask, Working, Done, Failed(String) }
#[derive(Clone, Copy, PartialEq)]
enum Hit { Close, First, Second, Go }
struct Setup { wnd: HWND, g: Gfx, surf: Surface, k: f32, job: Job, step: Step, was: Option<String>, opts: [bool; 2], knobs: [f32; 2], hero: f32, over: Option<Hit>, focus: usize, keys: bool, hot: Vec<(R, Hit)>, last: Instant, tracking: bool }
thread_local! { static SETUP: RefCell<Option<Setup>> = const { RefCell::new(None) }; }
fn with<T>(f: impl FnOnce(&mut Setup) -> T) -> Option<T> { SETUP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f))) }
const DONE: u32 = WM_APP + 20;
const C: R = r(44.0, 36.0, 400.0, 540.0);
const WIN: (f32, f32) = (488.0, 628.0);

struct View<'a> { job: Job, step: &'a Step, was: Option<&'a str>, knobs: [f32; 2], hero: f32, over: Option<Hit>, ring: Option<usize> }
fn draw(g: &Gfx, t: &Theme, v: &View, hot: &mut Vec<(R, Hit)>) {
    hot.clear(); let inst = v.job == Job::Install; let c = C;
    g.shadow(c, 28.0, 36.0, t.shadow); g.rect(c, 28.0, t.card); g.outline(r(c.x + 0.25, c.y + 0.25, c.w - 0.5, c.h - 0.5), 27.75, 0.5, t.edge);
    let x = r(c.x + c.w - 44.0, c.y + 16.0, 28.0, 28.0); let busy = *v.step == Step::Working;
    if !busy { g.dot(x.x + 14.0, x.y + 14.0, 14.0, if v.over == Some(Hit::Close) { t.fill2 } else { t.fill }); let (cx, cy) = (x.x + 14.0, x.y + 14.0); g.line((cx - 4.0, cy - 4.0), (cx + 4.0, cy + 4.0), 2.0, t.soft); g.line((cx + 4.0, cy - 4.0), (cx - 4.0, cy + 4.0), 2.0, t.soft); }
    let lift = 30.0 * (1.0 - v.hero).clamp(0.0, 1.0);
    hero(g, Art::Pro, r(c.x + 16.0, c.y + 22.0 - lift, 368.0, 230.0), v.hero, 1.0, false);
    let title = match (v.step, inst) { (Step::Done, true) => "Earshot is ready", (Step::Done, false) => "Earshot is gone", (Step::Failed(_), true) => "That didn\u{2019}t install", (Step::Failed(_), false) => "That didn\u{2019}t work", (_, true) => "Earshot", (_, false) => "Remove Earshot?" };
    g.text(title, c.x + 24.0, c.y + 258.0, c.w - 48.0, 26.0, Weight::Bold, Align::Center, t.text);
    let (a, b): (String, &str) = match (v.step, inst) {
        (Step::Failed(m), _) => (m.clone(), ""),
        (Step::Done, true) => ("Find it by the clock on your taskbar.".into(), "Connect your AirPods and the card shows up."),
        (Step::Done, false) => ("Your Windows settings are back how they were.".into(), ""),
        (_, true) => ("AirPods on Windows, without the dropouts.".into(), ""),
        (_, false) => ("Puts back the Windows settings it changed.".into(), ""),
    };
    if matches!(v.step, Step::Failed(_)) { g.para(&a, c.x + 32.0, c.y + 302.0, c.w - 64.0, 14.0, t.soft); }
    else { g.text(&a, c.x + 20.0, c.y + 297.0, c.w - 40.0, 14.0, Weight::Regular, Align::Center, t.soft); g.text(b, c.x + 20.0, c.y + 318.0, c.w - 40.0, 14.0, Weight::Regular, Align::Center, t.soft); }
    if matches!(v.step, Step::Ask | Step::Working) {
        let rows: &[&str] = if inst { &["Start with Windows", "Put a shortcut on the desktop"] } else { &["Also delete my settings and log"] };
        let box_ = r(c.x + 20.0, c.y + 338.0 + if inst { 0.0 } else { 26.0 }, c.w - 40.0, 48.0 * rows.len() as f32); g.rect(box_, 14.0, blend(t.fill, t.card, 0.35));
        for (i, n) in rows.iter().enumerate() {
            let y = box_.y + 48.0 * i as f32; let f = if busy { 0.45 } else { 1.0 };
            g.text(n, box_.x + 16.0, y + 14.5, box_.w - 90.0, 14.0, Weight::Medium, Align::Left, t.text.a(f));
            let sw = r(box_.x + box_.w - 60.0, y + 11.0, 44.0, 26.0); let k = v.knobs[i]; let kx = sw.x + 13.0 + 18.0 * k;
            g.rect(sw, 13.0, blend(t.track, GREEN, k).a(f)); g.dot(kx, sw.y + 14.0, 11.4, Col(0, 0.12)); g.dot(kx, sw.y + 13.0, 11.0, rgb(0xFFFFFF));
            if i > 0 { g.rect(r(box_.x + 16.0, y - 0.5, box_.w - 16.0, 1.0), 0.0, t.line); }
            if !busy { hot.push((r(box_.x, y, box_.w, 48.0), if i == 0 { Hit::First } else { Hit::Second })); }
        }
    }
    let go = r(c.x + 20.0, c.y + c.h - 94.0, c.w - 40.0, 48.0);
    let label = match (v.step, inst) { (Step::Ask, true) => if v.was.is_some() { "Update" } else { "Install" }, (Step::Ask, false) => "Remove", (Step::Working, true) => "Installing\u{2026}", (Step::Working, false) => "Removing\u{2026}", (Step::Done, true) => "Open Earshot", (Step::Done, false) => "Done", (Step::Failed(_), _) => "Try again" };
    let base = if !inst && *v.step == Step::Ask { rgb(0xD70015) } else { BLUE };
    g.rect(go, 14.0, if v.over == Some(Hit::Go) && !busy { blend(base, rgb(0), 0.10) } else { base }.a(if busy { 0.5 } else { 1.0 }));
    g.text(label, go.x, go.y + 13.5, go.w, 16.0, Weight::Medium, Align::Center, rgb(0xFFFFFF)); if !busy { hot.push((go, Hit::Go)); hot.push((x.grow(4.0), Hit::Close)); }
    let foot = match v.was { _ if !inst => String::new(), Some(w) if *v.step == Step::Ask && w != VERSION => format!("Version {w} to {VERSION}. Your settings are kept."), Some(_) if *v.step == Step::Ask => format!("Version {VERSION} is already installed."), _ => format!("Version {VERSION}. Installs just for you.") };
    if *v.step != Step::Done { g.text(&foot, c.x + 20.0, c.y + c.h - 33.0, c.w - 40.0, 12.0, Weight::Regular, Align::Center, t.soft); }
    if let Some((q, h)) = v.ring.and_then(|i| hot.get(i)) { let round = if *h == Hit::Close { 20.0 } else { 16.0 }; g.outline(q.grow(2.0), round, 2.0, if *h == Hit::Go { t.text } else { BLUE }); }
}

impl Setup {
    fn theme() -> Theme { if dark_apps() { DARK } else { LIGHT } }
    fn paint(&mut self) {
        let t = Self::theme(); let hot = RefCell::new(std::mem::take(&mut self.hot));
        let v = View { job: self.job, step: &self.step, was: self.was.as_deref(), knobs: self.knobs, hero: self.hero, over: self.over, ring: self.keys.then_some(self.focus) };
        self.g.draw(&self.surf, self.k, None, |g| draw(g, &t, &v, &mut hot.borrow_mut())); self.hot = hot.into_inner();
        unsafe {
            let b = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 }; let _ = GdiFlush();
            let _ = UpdateLayeredWindow(self.wnd, None, None, Some(&SIZE { cx: self.surf.w, cy: self.surf.h }), Some(self.surf.dc), Some(&POINT { x: 0, y: 0 }), COLORREF(0), Some(&b), ULW_ALPHA);
        }
    }
    fn wake(&mut self) { self.last = Instant::now(); unsafe { SetTimer(Some(self.wnd), 1, 10, None); } self.paint(); }
    fn tick(&mut self) {
        let dt = self.last.elapsed().as_secs_f32().min(0.05); self.last = Instant::now(); let calm = !motion();
        // Installing: the case opens. Removing: it closes once Earshot has gone.
        let want = if self.job == Job::Install || self.step != Step::Done { 1.0 } else { 0.0 }; let mut moving = false;
        if calm { self.hero = want; } else if self.hero != want { self.hero += (want - self.hero).clamp(-dt / 0.75, dt / 1.05); moving = true; }
        for i in 0..2 { let w = self.opts[i] as u8 as f32; let k = &mut self.knobs[i]; if calm || (w - *k).abs() < 0.01 { *k = w; } else { *k += (w - *k) * 0.26; moving = true; } }
        self.paint(); if !moving { unsafe { let _ = KillTimer(Some(self.wnd), 1); } }
    }
    fn hit(&mut self, h: Hit) {
        match h {
            Hit::Close => unsafe { let _ = PostMessageW(Some(self.wnd), WM_CLOSE, WPARAM(0), LPARAM(0)); },
            Hit::First => { self.opts[0] = !self.opts[0]; self.wake(); } Hit::Second => { self.opts[1] = !self.opts[1]; self.wake(); }
            Hit::Go => match (&self.step, self.job) {
                (Step::Working, _) => {}
                (Step::Done, Job::Install) => { open(&exe().display().to_string()); self.hit(Hit::Close); }
                (Step::Done, _) => self.hit(Hit::Close),
                _ => {
                    self.step = Step::Working; self.over = None; self.wake(); let (h, job, o) = (self.wnd.0 as isize, self.job, self.opts);
                    std::thread::spawn(move || unsafe {
                        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                        let r = if job == Job::Install { install(o[0], o[1]) } else { remove(o[0]) };
                        sleep(350); let _ = PostMessageW(Some(HWND(h as _)), DONE, WPARAM(0), LPARAM(Box::into_raw(Box::new(r.err())) as isize));
                    });
                }
            },
        }
    }
}

unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        WM_TIMER => { with(|s| s.tick()); }
        DONE => { let e = *Box::from_raw(lp.0 as *mut Option<String>); with(|s| { s.step = e.map_or(Step::Done, Step::Failed); s.focus = 0; s.wake(); }); }
        // Anywhere that isn't a control drags the window.
        WM_NCHITTEST => { let mut p = POINT { x: lo(lp), y: hi(lp) }; let _ = ScreenToClient(h, &mut p); return LRESULT(with(|s| { let (x, y) = (p.x as f32 / s.k, p.y as f32 / s.k); if s.hot.iter().any(|q| q.0.has(x, y)) { HTCLIENT } else { HTCAPTION } }).unwrap_or(HTCLIENT) as isize); }
        WM_MOUSEMOVE | WM_LBUTTONUP => { with(|s| {
            let (x, y) = (lo(lp) as f32 / s.k, hi(lp) as f32 / s.k); let o = s.hot.iter().find(|q| q.0.has(x, y)).map(|q| q.1);
            if !s.tracking { s.tracking = true; track(h); }
            if o != s.over { s.over = o; s.paint(); }
            if m == WM_LBUTTONUP { s.keys = false; if let Some(o) = o { s.hit(o); } }
        }); }
        WM_MOUSELEAVE => { with(|s| { s.tracking = false; s.over = None; s.paint(); }); }
        WM_KEYDOWN => { with(|s| { let n = s.hot.len().max(1); match VIRTUAL_KEY(wp.0 as u16) {
            VK_ESCAPE if s.step != Step::Working => s.hit(Hit::Close),
            VK_TAB => { s.focus = if !s.keys { 0 } else { (s.focus + if GetKeyState(VK_SHIFT.0 as i32) < 0 { n - 1 } else { 1 }) % n }; s.keys = true; s.paint(); }
            VK_RETURN if !s.keys => s.hit(Hit::Go),
            VK_RETURN | VK_SPACE if s.keys => if let Some(q) = s.hot.get(s.focus).map(|q| q.1) { s.hit(q) },
            _ => {}
        } }); }
        WM_DPICHANGED | WM_DISPLAYCHANGE | WM_SETTINGCHANGE => { with(|s| s.paint()); }
        WM_CLOSE if with(|s| s.step == Step::Working) == Some(true) => {}
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(h, m, wp, lp),
    }
    LRESULT(0)
}

fn window(job: Job) -> Result<()> {
    unsafe {
        // A second installer just brings the first one forward.
        if let Ok(h) = FindWindowW(w!("EarshotSetup"), None) { let _ = SetForegroundWindow(h); return Ok(()); }
        let inst: HINSTANCE = GetModuleHandleW(None)?.into(); let icon = LoadIconW(Some(inst), PCWSTR(1 as _)).unwrap_or_default();
        RegisterClassExW(&WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc), hInstance: inst, hIcon: icon, hCursor: LoadCursorW(None, IDC_ARROW)?, lpszClassName: w!("EarshotSetup"), ..Default::default() });
        let mut p = POINT::default(); let _ = GetCursorPos(&mut p); let mon = MonitorFromPoint(p, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() }; let _ = GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96, 96); let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy); let a = mi.rcWork;
        let k = (dx as f32 / 96.0).min((a.bottom - a.top) as f32 / WIN.1); let (pw, ph) = ((WIN.0 * k) as i32, (WIN.1 * k) as i32);
        let wnd = CreateWindowExW(WS_EX_LAYERED | WS_EX_APPWINDOW, w!("EarshotSetup"), if job == Job::Install { w!("Install Earshot") } else { w!("Remove Earshot") }, WS_POPUP | WS_SYSMENU | WS_MINIMIZEBOX, (a.left + a.right - pw) / 2, (a.top + a.bottom - ph) / 2, pw, ph, None, None, Some(inst), None)?;
        let was = installed(); let run = reg_string(HKEY_CURRENT_USER, RUN, "Earshot").is_some(); let desk = links()[1].as_ref().is_some_and(|p| p.exists());
        let opts = if job == Job::Install { [run || was.is_none(), desk] } else { [false, false] };
        let s = Setup { wnd, g: Gfx::new()?, surf: Surface::new(pw, ph)?, k, job, step: Step::Ask, was, opts, knobs: opts.map(|o| o as u8 as f32), hero: if job == Job::Install { 0.0 } else { 1.0 }, over: None, focus: 0, keys: false, hot: vec![], last: Instant::now(), tracking: false };
        SETUP.with(|a| *a.borrow_mut() = Some(s));
        with(|s| s.wake()); let _ = ShowWindow(wnd, SW_SHOW); let _ = SetForegroundWindow(wnd);
        let mut m = MSG::default(); while GetMessageW(&mut m, None, 0, 0).0 > 0 { let _ = TranslateMessage(&m); DispatchMessageW(&m); }
        SETUP.with(|a| *a.borrow_mut() = None); Ok(())
    }
}

/// Pictures of each installer screen, for checking.
#[cfg(feature = "demo")]
pub fn shots(g: &Gfx, k: f32, save: &dyn Fn(&str, &Surface, Option<u32>)) -> Result<()> {
    let bad = Step::Failed("Earshot is still running. Quit it from the tray icon, then try again.".into());
    for (tn, t, bg) in [("light", LIGHT, 0xC9D3DE), ("dark", DARK, 0x2B3440)] {
        for (n, job, step, was, hero) in [("new", Job::Install, Step::Ask, None, 1.0), ("update", Job::Install, Step::Ask, Some("1.0.0"), 1.0), ("busy", Job::Install, Step::Working, None, 1.0), ("done", Job::Install, Step::Done, None, 1.0), ("failed", Job::Install, bad.clone(), None, 1.0), ("remove", Job::RemoveNow, Step::Ask, None, 1.0), ("removed", Job::RemoveNow, Step::Done, None, 0.0)] {
            let f = Surface::new((WIN.0 * k) as i32, (WIN.1 * k) as i32)?; let hot = RefCell::new(vec![]); let v = View { job, step: &step, was, knobs: [(job == Job::Install) as u8 as f32, 0.0], hero, over: None, ring: None };
            g.draw(&f, k, None, |g| draw(g, &t, &v, &mut hot.borrow_mut())); save(&format!("setup_{n}_{tn}"), &f, Some(bg));
        }
    }
    Ok(())
}
