//! The background thread: watches the buds, runs the watchdog, and tells the windows what to show.
use crate::{audio::{self, Hold}, bt, power, util::*};
use earshot_core::*;
use std::sync::{atomic::Ordering::Relaxed, mpsc::{Receiver, RecvTimeoutError, Sender}, Arc, Mutex};
use std::{path::PathBuf, time::Duration};
use windows::Win32::{Foundation::{HWND, LPARAM, WPARAM}, Media::Audio::DEVICE_STATE_DISABLED, System::{Com::*, Registry::HKEY_CURRENT_USER}, UI::WindowsAndMessaging::{PostMessageW, WM_APP}};

pub const WM_STATE: u32 = WM_APP + 1;
pub const WM_CARD: u32 = WM_APP + 2;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Status { NoDevice, RadioOff, Connected, Connecting, Reconnecting, Disconnected }

#[derive(Clone, PartialEq, Debug)]
pub struct Entry { pub when: [u16; 5], pub cause: Cause, pub back_ms: Option<u64>, pub open: bool, pub weak: bool }

#[derive(Clone, PartialEq, Debug)]
pub struct Settings { pub keep: bool, pub unfreeze: bool, pub reconnect: bool, pub mic: bool, pub switch: bool, pub card: bool, pub last: u64, pub seen_setup: bool, pub pinned: bool }
impl Default for Settings { fn default() -> Self { Self { keep: true, unfreeze: true, reconnect: true, mic: true, switch: true, card: true, last: 0, seen_setup: false, pinned: false } } }

#[derive(Clone, PartialEq, Debug)]
pub struct Snapshot {
    pub status: Status, pub name: String, pub model: String, pub kind: Kind, pub art: Art, pub battery: Battery, pub in_case: bool,
    pub set: Settings, pub awake: bool, pub power_busy: bool, pub radio_busy: bool, pub startup: bool, pub plain: bool, pub restart: bool, pub mic_user: Option<String>, pub mic_blocked: bool, pub note: Option<&'static str>, pub log: Vec<Entry>,
}
impl Default for Snapshot {
    fn default() -> Self { Self { status: Status::NoDevice, name: "AirPods".into(), model: String::new(), kind: Kind::Buds, art: Art::Buds, battery: Battery::default(), in_case: false, set: Settings::default(), awake: false, power_busy: false, radio_busy: false, startup: false, plain: false, restart: false, mic_user: None, mic_blocked: false, note: None, log: vec![] } }
}
impl Snapshot { pub fn all_fixed(&self) -> bool { self.set.keep && self.set.unfreeze && self.set.reconnect && self.awake && self.plain } }

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Opt { Keep, Unfreeze, Reconnect, Mic, Switch, Card, Awake, Plain, Startup }
#[derive(Clone, Copy, Debug)]
pub enum Cmd { Connect, Disconnect, Set(Opt, bool), FixAll, ResetSound, MicDone(bool), Pinned, RestartRadio, RadioDone(bool), PowerDone(bool), Watching(bool), Refresh, Woke, ClearLog, Quit }

pub fn folder() -> PathBuf { let p = PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Earshot"); let _ = std::fs::create_dir_all(&p); p }
fn save(name: &str, text: String) { let (t, f) = (folder().join(format!("{name}.new")), folder().join(name)); if std::fs::write(&t, text).is_ok() { let _ = std::fs::rename(t, f); } }

/// A plain running record of what the connection did, for working out faults afterwards.
pub fn record(what: &str) {
    use std::io::Write;
    let p = folder().join("log.txt"); let l = local();
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > 400_000) { let _ = std::fs::rename(&p, folder().join("log-older.txt")); }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) { let _ = write!(f, "{:04}-{:02}-{:02} {:02}:{:02}:{:02}  {what}\r\n", l.wYear, l.wMonth, l.wDay, l.wHour, l.wMinute, l.wSecond); }
}
/// Windows only reads the codec setting when it starts. True while a change is waiting for that.
fn codec_waiting() -> bool {
    let up = now() / 1000; let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let changed: u64 = std::fs::read_to_string(folder().join("codec-changed.txt")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    changed != 0 && changed > t.saturating_sub(up)
}
pub fn log_path() -> PathBuf { folder().join("log.txt") }
fn result<T>(r: &windows::core::Result<T>) -> String { match r { Ok(_) => "accepted".into(), Err(e) => format!("refused, {:#010x} {}", e.code().0, e.message().trim()) } }

impl Settings {
    pub fn load() -> Self {
        let mut s = Self::default();
        let text = std::fs::read_to_string(folder().join("settings.txt")).unwrap_or_default();
        // 1.0's "Turn on every fix" switched the microphone off. That's no longer needed, so undo it once.
        let old = !text.contains("settings-version=2");
        for l in text.lines() {
            let Some((k, v)) = l.split_once('=') else { continue }; let b = v.trim() == "on";
            match k.trim() { "keep-open" => s.keep = b, "unfreeze" => s.unfreeze = b, "reconnect" => s.reconnect = b, "microphone" => s.mic = b || old, "tray-pinned" => s.pinned = b, "switch-output" => s.switch = b, "show-card" => s.card = b, "setup-seen" => s.seen_setup = b, "last" => s.last = u64::from_str_radix(v.trim(), 16).unwrap_or(0), _ => {} }
        }
        s
    }
    pub fn store(&self) {
        let o = |b: bool| if b { "on" } else { "off" };
        save("settings.txt", format!("settings-version=2\nkeep-open={}\nunfreeze={}\nreconnect={}\nmicrophone={}\nswitch-output={}\nshow-card={}\nsetup-seen={}\ntray-pinned={}\nlast={:012x}\n", o(self.keep), o(self.unfreeze), o(self.reconnect), o(self.mic), o(self.switch), o(self.card), o(self.seen_setup), o(self.pinned), self.last));
    }
}
fn cause_key(c: Cause) -> &'static str { match c { Cause::LinkLost => "lost", Cause::Froze => "froze", Cause::NoSound => "silent", Cause::NoMic => "nomic" } }
fn load_log() -> Vec<Entry> {
    std::fs::read_to_string(folder().join("dropouts.csv")).unwrap_or_default().lines().filter_map(|l| {
        let p: Vec<&str> = l.split(',').collect();
        if p.len() != 8 { return None; }
        let mut when = [0u16; 5]; for i in 0..5 { when[i] = p[i].parse().ok()?; }
        let cause = match p[5] { "lost" => Cause::LinkLost, "froze" => Cause::Froze, "silent" => Cause::NoSound, "nomic" => Cause::NoMic, _ => return None };
        Some(Entry { when, cause, back_ms: p[6].parse().ok(), open: false, weak: p[7] == "weak" })
    }).collect()
}
fn store_log(l: &[Entry]) {
    save("dropouts.csv", l.iter().map(|e| format!("{},{},{},{},{},{},{},{}\n", e.when[0], e.when[1], e.when[2], e.when[3], e.when[4], cause_key(e.cause), e.back_ms.map_or(String::new(), |m| m.to_string()), if e.weak { "weak" } else { "" })).collect());
}

pub const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
fn startup_line() -> String { format!("\"{}\" --background", std::env::current_exe().unwrap_or_default().display()) }

struct Engine {
    ui: isize, shared: Arc<Mutex<Snapshot>>, tx: Sender<Cmd>, s: Snapshot,
    list: Vec<bt::Device>, dev: Option<bt::Device>, listed_at: u64, radio: bool,
    dog: Watchdog, scan: Option<bt::Scanner>, watching: bool, watch_since: u64, last_burst: u64, audio_since: u64,
    connecting_until: u64, note_until: u64, was_default: bool, mic_failed: bool, first: bool, last_tick: u64, awake_at: u64,
    heard_playing: u64, deaf_from: Option<u64>, knows_playing: bool, mic_live: Option<String>, mic_roles: (bool, bool), mic_steady: u32, mic_was: Option<String>, traced: (bool, bool, bool, Option<Status>, i32),
    hold: &'static Hold, en: windows::Win32::Media::Audio::IMMDeviceEnumerator,
}

pub fn run(ui: isize, shared: Arc<Mutex<Snapshot>>, tx: Sender<Cmd>, rx: Receiver<Cmd>) {
    unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
    let en = loop { match audio::enumerator() { Ok(e) => break e, Err(_) => sleep(2000) } };
    let hold: &'static Hold = Box::leak(Box::default());
    std::thread::spawn(move || audio::hold_thread(hold));
    let s = Snapshot { set: Settings::load(), log: load_log(), awake: power::awake(), plain: power::plain_codec(), startup: reg_string(HKEY_CURRENT_USER, RUN, "Earshot").is_some(), ..Default::default() };
    // If the app was moved, point the startup entry at where it is now.
    if s.startup { reg_set(HKEY_CURRENT_USER, RUN, "Earshot", Reg::Text(&startup_line())); }
    let mut e = Engine { ui, shared, tx, s, list: vec![], dev: None, listed_at: 0, radio: true, dog: Watchdog::new(), scan: bt::Scanner::new().ok(), watching: false, watch_since: 0, last_burst: 0, audio_since: 0, connecting_until: 0, note_until: 0, was_default: false, mic_failed: false, first: true, last_tick: now(), awake_at: 0, heard_playing: 0, deaf_from: None, knows_playing: false, mic_live: None, mic_roles: (false, false), mic_steady: 0, mic_was: None, traced: (false, false, false, None, 0), hold, en };
    let cv = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"; let hk = windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    record(&format!("---- Earshot {} started. Windows build {}.{}. Bluetooth: {}", env!("CARGO_PKG_VERSION"), reg_string(hk, cv, "CurrentBuild").unwrap_or_default(), reg_dword(hk, cv, "UBR").unwrap_or(0), bt::adapter())); record(&format!("settings: keep open {}, unfreeze {}, reconnect {}, microphone {}, bluetooth awake {}, codec {}", e.s.set.keep, e.s.set.unfreeze, e.s.set.reconnect, e.s.set.mic, e.s.awake, if e.s.plain { "SBC" } else { "AAC" }));
    loop {
        e.tick();
        let mut cmd = rx.recv_timeout(Duration::from_millis(1000));
        loop {
            match cmd {
                Ok(Cmd::Quit) | Err(RecvTimeoutError::Disconnected) => { if let Some(s) = &mut e.scan { s.set(false); } return; }
                Ok(c) => e.handle(c),
                Err(RecvTimeoutError::Timeout) => break,
            }
            cmd = rx.try_recv().map_err(|_| RecvTimeoutError::Timeout);
        }
    }
}

impl Engine {
    fn publish(&mut self) {
        let mut g = self.shared.lock().unwrap();
        if *g != self.s { *g = self.s.clone(); drop(g); self.post(WM_STATE); }
    }
    fn post(&self, m: u32) { unsafe { let _ = PostMessageW(Some(HWND(self.ui as _)), m, WPARAM(0), LPARAM(0)); } }
    fn say(&mut self, t: &'static str) { self.s.note = Some(t); self.note_until = now() + 8_000; }
    fn eps(&self) -> Vec<audio::Endpoint> { self.dev.as_ref().map_or(vec![], |d| audio::endpoints(&self.en, d.container, d.addr)) }

    fn link(&mut self, on: bool) -> bool {
        let e = self.eps();
        if on { let _ = audio::set_mic(&e, self.s.set.mic); }
        let r = audio::link(&self.en, &e, on, true, self.s.set.mic || !on);
        record(&format!("asked Windows to {} them: {}", if on { "connect" } else { "disconnect" }, result(&r)));
        r.is_ok()
    }
    fn link_mic(&mut self) {
        let e = self.eps(); let _ = audio::set_mic(&e, true);
        record(&format!("asked Windows for the microphone: {}", result(&audio::link(&self.en, &e, true, false, true))));
    }
    /// Turns the hands-free service on if Windows has it off. Only asks for administrator
    /// permission if Windows won't do it without.
    fn unblock_mic(&mut self) {
        let Some(d) = &self.dev else { return }; let (a, tx) = (d.addr, self.tx.clone());
        std::thread::spawn(move || { unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); } let ok = bt::hands_free_on(a) || power::request(&format!("--hands-free={a:012x}")); let _ = tx.send(Cmd::MicDone(ok)); });
    }
    fn sound_live(&self) -> bool { self.eps().iter().any(|e| e.output && e.active()) }
    /// Starts the connection over. The old link has to be completely gone before asking for a new
    /// one: then sound is back in a couple of seconds instead of up to a minute.
    fn reset(&mut self) {
        let Some(addr) = self.dev.as_ref().map(|d| d.addr) else { return }; let t = now();
        *self.hold.target.lock().unwrap() = None; self.hold.frozen.store(false, Relaxed); self.heard_playing = 0;
        if let Some(s) = &mut self.scan { s.set(false); }
        self.link(false); sleep(200);
        let cut = bt::drop_link(addr); let mut i = 0;
        while bt::linked(addr) && i < 50 { sleep(100); i += 1; }
        record(&format!("old link closed: {}, gone after {:.1} s", if cut { "accepted" } else { "refused" }, (now() - t) as f32 / 1000.0));
        sleep(900);
        for turn in 0..2 {
            if self.sound_live() { break; }
            if turn == 0 || !bt::linked(addr) { self.link(true); }
            for _ in 0..25 { if self.sound_live() { break; } sleep(200); }
        }
        record(&format!("{} {:.1} s after the reset began", if self.sound_live() { "sound live" } else { "still no sound" }, (now() - t) as f32 / 1000.0));
        self.last_tick = now();
    }

    fn handle(&mut self, c: Cmd) {
        match c {
            Cmd::Connect => {
                self.dog.user_connect(); self.connecting_until = now() + 12_000; self.s.note = None; self.s.status = Status::Connecting; self.publish();
                // Still half connected from last time: clear that out first.
                if self.dev.as_ref().is_some_and(|d| bt::linked(d.addr)) && !self.sound_live() { self.reset(); self.connecting_until = now() + 12_000; }
                else if !self.link(true) { self.connecting_until = 0; self.say("Windows couldn\u{2019}t start the connection"); }
            }
            Cmd::Disconnect => { self.dog.user_disconnect(); self.connecting_until = 0; *self.hold.target.lock().unwrap() = None; record("disconnect asked for by hand"); self.link(false); if let Some(d) = &self.dev { sleep(200); bt::drop_link(d.addr); } }
            Cmd::Set(o, v) => {
                match o {
                    Opt::Keep => self.s.set.keep = v, Opt::Unfreeze => self.s.set.unfreeze = v, Opt::Reconnect => self.s.set.reconnect = v,
                    Opt::Switch => self.s.set.switch = v, Opt::Card => self.s.set.card = v,
                    Opt::Mic => { self.s.set.mic = v; let r = audio::set_mic(&self.eps(), v); self.mic_failed = r.is_err(); record(&format!("microphone switched {} by hand: {}", if v { "on" } else { "off" }, result(&r))); if self.mic_failed { self.s.set.mic = !v; self.say("Windows wouldn\u{2019}t change the microphone"); }
                        else if v { if self.s.mic_blocked { self.unblock_mic(); } else if self.mic_live.is_none() { self.link_mic(); } else if let Some(m) = &self.mic_live { let _ = audio::set_default_mic(m, false); } } }
                    Opt::Startup => { let line = startup_line(); reg_set(HKEY_CURRENT_USER, RUN, "Earshot", if v { Reg::Text(&line) } else { Reg::Gone }); self.s.startup = reg_string(HKEY_CURRENT_USER, RUN, "Earshot").is_some(); }
                    Opt::Awake => self.ask_power(if v { "--keep-awake=on" } else { "--keep-awake=off" }),
                    Opt::Plain => self.ask_power(if v { "--plain-codec=on" } else { "--plain-codec=off" }),
                }
                self.s.set.store();
            }
            Cmd::FixAll => {
                self.s.set.keep = true; self.s.set.unfreeze = true; self.s.set.reconnect = true;
                self.s.set.store();
                match (self.s.awake, self.s.plain) { (false, false) => self.ask_power("--keep-awake=on --plain-codec=on"), (false, true) => self.ask_power("--keep-awake=on"), (true, false) => self.ask_power("--plain-codec=on"), _ => {} }
            }
            Cmd::ResetSound => {
                record("reset asked for by hand");
                self.dog.user_connect(); self.dog.phase = Phase::Idle; self.connecting_until = now() + 15_000; self.s.note = None; self.s.status = Status::Connecting; self.publish();
                self.reset(); self.connecting_until = now() + 12_000;
            }
            Cmd::MicDone(ok) => { record(&format!("hands-free service on: {ok}")); if ok { sleep(1500); self.link_mic(); } else { self.say("Windows wouldn\u{2019}t switch their mic on"); } }
            Cmd::Pinned => { self.s.set.pinned = true; self.s.set.store(); }
            Cmd::PowerDone(ok) => { self.s.power_busy = false; self.s.awake = power::awake(); let p = power::plain_codec();
                if p != self.s.plain { self.s.plain = p; let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()); let _ = std::fs::write(folder().join("codec-changed.txt"), t.to_string()); self.s.restart = codec_waiting(); record(if p { "codec set to SBC, waiting for a restart" } else { "codec set back, waiting for a restart" }); }
                if !ok { self.say("Bluetooth power setting wasn\u{2019}t changed"); } }
            Cmd::RestartRadio => if !self.s.radio_busy {
                self.s.radio_busy = true; let tx = self.tx.clone();
                std::thread::spawn(move || { unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); } let _ = tx.send(Cmd::RadioDone(bt::restart_radio().is_ok())); });
            },
            Cmd::RadioDone(ok) => { self.s.radio_busy = false; self.listed_at = 0; if ok { self.handle(Cmd::Connect); } else { self.say("Windows wouldn\u{2019}t restart Bluetooth"); } }
            Cmd::Watching(v) => { self.watching = v; self.watch_since = now(); if v && !self.s.set.seen_setup { self.s.set.seen_setup = true; self.s.set.store(); } self.listed_at = 0; }
            Cmd::Refresh => self.listed_at = 0,
            Cmd::Woke => { self.dog.woke(); self.listed_at = 0; }
            Cmd::ClearLog => { self.s.log.clear(); store_log(&[]); }
            Cmd::Quit => {}
        }
        self.publish();
    }
    fn ask_power(&mut self, job: &'static str) {
        if self.s.power_busy { return; }
        self.s.power_busy = true; let tx = self.tx.clone();
        std::thread::spawn(move || { unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); } let _ = tx.send(Cmd::PowerDone(power::request(job))); });
    }

    fn choose(&mut self) {
        let t = now();
        if t - self.listed_at < 10_000 && self.listed_at != 0 { return; }
        self.listed_at = t; self.radio = bt::radio_on();
        if self.scan.is_none() { self.scan = bt::Scanner::new().ok(); if let (Some(s), Some(d)) = (&self.scan, &self.dev) { s.heard.lock().unwrap().want = Some(d.pid); } }
        self.list = bt::paired();
        let live = self.list.iter().find(|d| audio::endpoints(&self.en, d.container, d.addr).iter().any(|e| e.output && e.active()));
        let keep = self.dev.as_ref().and_then(|d| self.list.iter().find(|x| x.addr == d.addr));
        // Stay with the current pair while it's being recovered; otherwise go with whichever is playing.
        let last = self.s.set.last;
        let pick = if self.dog.recovering() { keep.or(live) } else {
            live.or_else(|| self.list.iter().find(|d| d.linked)).or(keep).or_else(|| self.list.iter().find(|d| d.addr == last)).or_else(|| self.list.first())
        }.cloned();
        if pick.as_ref().map(|d| d.addr) != self.dev.as_ref().map(|d| d.addr) {
            self.s.battery = Battery::default(); self.dog = Watchdog::new(); self.mic_failed = false;
            if let Some(s) = &self.scan { let mut h = s.heard.lock().unwrap(); *h = Default::default(); h.want = pick.as_ref().map(|d| d.pid); }
        }
        self.dev = pick;
        if let Some(d) = &self.dev { let (m, k) = model(d.pid); self.s.name = d.name.clone(); self.s.model = m.into(); self.s.kind = k; self.s.art = art(d.pid); }
    }

    fn tick(&mut self) {
        let t = now();
        if t - self.last_tick > 6_000 { self.dog.woke(); self.listed_at = 0; }
        self.last_tick = t;
        self.choose();
        if self.awake_at == 0 || t - self.awake_at > 30_000 { self.awake_at = t; if !self.s.power_busy { self.s.awake = power::awake(); self.s.plain = power::plain_codec(); self.s.restart = codec_waiting(); } }
        if self.s.note.is_some() && t > self.note_until { self.s.note = None; }
        let Some(dev) = self.dev.clone() else {
            self.s.status = if self.radio { Status::NoDevice } else { Status::RadioOff };
            *self.hold.target.lock().unwrap() = None; if let Some(s) = &mut self.scan { s.set(false); }
            self.first = false; self.publish(); return;
        };
        let eps = self.eps();
        let out = eps.iter().filter(|e| e.output && e.active()).min_by_key(|e| e.via == audio::Via::Calls).cloned();
        let switched_off = out.is_none() && eps.iter().any(|e| e.output && e.via == audio::Via::Music && e.state == DEVICE_STATE_DISABLED);
        let linked = bt::linked(dev.addr);
        let mic = audio::live_mic(&eps).map(|m| m.id.clone());
        let user = mic.as_ref().and_then(|m| audio::mic_user(&self.en, m));

        let seen = self.scan.as_ref().and_then(|s| s.heard.lock().unwrap().last);
        if let Some((ad, at, _)) = seen {
            let mut b = ad.battery;
            b.case = b.case.or(self.s.battery.case); b.left = b.left.or(self.s.battery.left); b.right = b.right.or(self.s.battery.right);
            self.s.battery = b; self.s.in_case = ad.both_in_case && t.saturating_sub(at) < 60_000;
        }
        // The buds say in their broadcast whether sound is reaching them. If Windows is sending it and
        // several fresh broadcasts say nothing is arriving, the link is dead even though it looks fine.
        let streaming = self.hold.holding.load(Relaxed) && !self.hold.frozen.load(Relaxed) && user.is_none();
        if let Some((a, at, _)) = seen.filter(|(_, at, _)| t.saturating_sub(*at) < 1_500) {
            if a.busy { self.heard_playing = at; self.knows_playing = true; self.deaf_from = None; } else if streaming { self.deaf_from.get_or_insert(t); }
        } else if t.saturating_sub(seen.map_or(0, |s| s.1)) > 4_000 { self.deaf_from = None; }
        if !streaming { self.deaf_from = None; }
        let deaf = self.knows_playing && self.deaf_from.is_some_and(|d| t - d > 6_000);
        if deaf { record("Windows is sending sound but the buds say none is arriving"); self.deaf_from = None; }
        let acts = self.dog.tick(Input {
            now: t, audio: out.is_some(), link: linked && !switched_off && !self.s.radio_busy && t > self.connecting_until, frozen: self.hold.frozen.load(Relaxed) || deaf,
            seen: seen.map(|(a, at, _)| Seen { age: t.saturating_sub(at), both_in_case: a.both_in_case, busy: a.busy }),
            reconnect: self.s.set.reconnect && self.radio && !self.s.radio_busy, unfreeze: self.s.set.unfreeze,
            mic_busy: user.is_some(), mic_missing: self.s.set.mic && !self.mic_failed && mic.is_none() && eps.iter().any(|e| !e.output),
            quiet: t.saturating_sub(self.hold.last_sound.load(Relaxed)) > 4_000,
        });
        if out.is_some() { self.connecting_until = 0; }

        // Hold the stream open, and remember whether the buds were the chosen output.
        self.hold.enabled.store(self.s.set.keep, Relaxed);
        if let (Some(o), Phase::Up { .. }) = (&out, self.dog.phase) {
            { let mut g = self.hold.target.lock().unwrap(); if g.as_ref() != Some(&o.id) { *g = Some(o.id.clone()); } }
            if !acts.iter().any(|a| matches!(a, Out::Connected | Out::Recovered(..))) { self.was_default = audio::default_output(&self.en).as_ref() == Some(&o.id); }
        } else { *self.hold.target.lock().unwrap() = None; }
        // Windows brings the microphone back after updates and re-pairing, so check each time.
        // It also has to be switched back on if it was off when the setting changed.
        if !self.mic_failed && audio::mic_on(&eps) == Some(!self.s.set.mic) { let r = audio::set_mic(&eps, self.s.set.mic); self.mic_failed = r.is_err(); record(&format!("microphone set to {}: {}", if self.s.set.mic { "on" } else { "off" }, result(&r))); }

        // The microphone can turn up a few seconds after the sound does. When it appears, make it
        // the one for calls, or give back whatever it was before a drop.
        if mic != self.mic_live {
            if let (Some(m), true) = (&mic, self.s.set.mic) {
                let (every, calls) = self.mic_roles; let have = audio::mic_roles(&self.en, m);
                if (every && !have.0) || ((calls || self.s.set.switch) && !have.1) { let _ = audio::set_default_mic(m, every); }
            }
            self.mic_live = mic.clone(); self.mic_steady = 0;
        } else if let Some(m) = &mic { self.mic_steady += 1; if self.mic_steady > 3 { self.mic_roles = audio::mic_roles(&self.en, m); } }
        self.s.mic_blocked = self.s.set.mic && !eps.is_empty() && !eps.iter().any(|e| !e.output);
        if user != self.mic_was { record(&match (&self.mic_was, &user) { (_, Some(u)) => format!("microphone in use by {u}"), (Some(u), None) => format!("{u} let go of the microphone"), _ => String::new() }); self.mic_was = user.clone(); }
        self.s.mic_user = user;

        let mut todo = None;
        for a in acts {
            record(&match a { Out::Connected => String::from("connected, sound is live"), Out::Dropped(c) => format!("FAULT: {c:?}"), Out::Recovered(_, ms) => format!("back after {:.1} s", ms as f32 / 1000.0), Out::PutAway => "put away in the case".into(), Out::TakenOver => "another device is using them".into(), Out::StoppedTrying(_) => "stopped trying".into(), Out::Reconnect => "trying to reconnect".into(), Out::Reset => "resetting the link".into(), Out::ConnectMic => "microphone hasn't come up".into() });
            match a {
                Out::Connected => {
                    self.audio_since = t; self.mic_failed = false;
                    if self.s.set.last != dev.addr { self.s.set.last = dev.addr; self.s.set.store(); }
                    if !self.first {
                        if let (true, Some(o)) = (self.s.set.switch, &out) { let _ = audio::set_default(&o.id); }
                        if self.s.set.card { self.post(WM_CARD); }
                    }
                }
                Out::Dropped(cause) => {
                    let l = local();
                    self.s.log.insert(0, Entry { when: [l.wYear, l.wMonth, l.wDay, l.wHour, l.wMinute], cause, back_ms: None, open: true, weak: seen.is_some_and(|(_, at, r)| t.saturating_sub(at) < 180_000 && r < -74) });
                    self.s.log.truncate(50); store_log(&self.s.log);
                }
                Out::Recovered(_, ms) => {
                    self.audio_since = t;
                    if let Some(e) = self.s.log.first_mut().filter(|e| e.open) { e.open = false; e.back_ms = Some(ms); }
                    store_log(&self.s.log);
                    if let (true, Some(o)) = (self.was_default, &out) { if audio::default_output(&self.en).as_ref() != Some(&o.id) { let _ = audio::set_default(&o.id); } }
                }
                // Put away or picked up by a phone: not a fault, so it doesn't belong in the list.
                Out::PutAway | Out::TakenOver => { if self.s.log.first().is_some_and(|e| e.open) { self.s.log.remove(0); store_log(&self.s.log); } }
                Out::StoppedTrying(_) => { if let Some(e) = self.s.log.first_mut() { e.open = false; } }
                Out::Reconnect | Out::Reset | Out::ConnectMic => todo = Some(a),
            }
        }
        if let (Some(e), false) = (self.s.log.first_mut().filter(|e| e.open && e.cause == Cause::NoSound), out.is_none()) { e.open = false; e.back_ms = Some(0); store_log(&self.s.log); }
        if matches!(self.dog.phase, Phase::Idle) && !linked { if let Some(e) = self.s.log.first_mut().filter(|e| e.open) { e.open = false; } }

        let before = self.s.status;
        self.s.status = if !self.radio && !self.s.radio_busy { Status::RadioOff } else if out.is_some() && !matches!(self.dog.phase, Phase::Down { .. }) { Status::Connected }
            else if self.dog.recovering() && self.s.set.reconnect { Status::Reconnecting } else if t < self.connecting_until { Status::Connecting } else { Status::Disconnected };
        if before == Status::Connecting && self.s.status == Status::Disconnected && self.s.note.is_none() { self.say("Couldn\u{2019}t reach them. Take them out of the case nearby."); }

        // Listening shares the radio with the sound, and some adapters stutter when asked to do both.
        // So: right after connecting, when the card is opened, and when nothing is playing.
        let up = self.s.status == Status::Connected;
        let quiet = t.saturating_sub(self.hold.last_sound.load(Relaxed)) > 20_000;
        let burst = up && (t - self.audio_since < 15_000 || (quiet && (t - self.last_burst < 4_000 || { let due = t - self.last_burst > 120_000; if due { self.last_burst = t; } due })));
        let scan = self.radio && (self.dog.needs_scan() || burst || (self.watching && (!up || t - self.watch_since < 6_000)));
        if let Some(s) = &mut self.scan { s.set(scan); }

        let trace = (out.is_some(), linked, mic.is_some(), Some(self.s.status), self.hold.holding.load(Relaxed) as i32 + 2 * self.hold.frozen.load(Relaxed) as i32);
        if trace != self.traced {
            let near = seen.filter(|(_, at, _)| t.saturating_sub(*at) < 180_000).map_or("not heard lately".into(), |(a, at, r)| format!("heard {} s ago at {r} dBm{}{}", t.saturating_sub(at) / 1000, if a.both_in_case { ", in case" } else { "" }, if a.busy { ", playing" } else { "" }));
            record(&format!("{:?}: sound {}, link {}, mic {}, stream {}; {near}", self.s.status, if trace.0 { "live" } else { "off" }, if linked { "up" } else { "down" }, if trace.2 { "live" } else if self.s.mic_blocked { "missing" } else { "off" }, match trace.4 { 0 => "idle", 1 => "running", _ => "FROZEN" }));
            self.traced = trace;
        }

        self.first = false;
        self.publish();
        match todo { Some(Out::Reconnect) => { self.link(true); } Some(Out::Reset) => self.reset(), Some(Out::ConnectMic) => self.link_mic(), _ => {} }
    }
}

/// Stands in for real hardware when checking the windows: connects after two seconds.
#[cfg(feature = "demo")]
pub fn pretend(ui: isize, shared: Arc<Mutex<Snapshot>>, rx: Receiver<Cmd>) {
    let post = |m| unsafe { let _ = PostMessageW(Some(HWND(ui as _)), m, WPARAM(0), LPARAM(0)); };
    let c = |p| Some(Cell { pct: p, charging: false });
    sleep(2000);
    { let mut s = shared.lock().unwrap(); s.status = Status::Connected; s.name = "AirPods 4".into(); s.art = Art::Four; s.battery = Battery { left: c(80), right: c(90), case: c(60) }; }
    post(WM_STATE); post(WM_CARD);
    for m in rx { match m { Cmd::Quit => return, Cmd::Disconnect => shared.lock().unwrap().status = Status::Disconnected, Cmd::Connect => shared.lock().unwrap().status = Status::Connected, _ => continue } post(WM_STATE); }
}
