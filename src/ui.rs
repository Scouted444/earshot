//! Everything on screen: the tray icon, the card, and the settings window. All on one thread.
use crate::{engine::{log_path, Cmd, Cmd::*, Entry, Opt, Settings, Snapshot, Status, WM_CARD, WM_STATE}, gfx::*, util::*};
use earshot_core::*;
use std::{cell::RefCell, sync::{mpsc::Sender, Arc, Mutex}, time::Instant};
use windows::core::{w, Result, BOOL, PCWSTR};
use windows::Win32::{
    Foundation::*, Graphics::{Dwm::*, Gdi::*}, System::{LibraryLoader::GetModuleHandleW, Registry::HKEY_CURRENT_USER},
    UI::{Controls::WM_MOUSELEAVE, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
};

// ---------------------------------------------------------------- colours

#[derive(Clone, Copy)]
pub struct Theme { pub page: Col, pub card: Col, pub text: Col, pub soft: Col, pub fill: Col, pub fill2: Col, pub line: Col, pub track: Col, pub shadow: f32, pub edge: Col, pub link: Col }
pub const LIGHT: Theme = Theme { page: rgb(0xF2F2F6), card: rgb(0xFFFFFF), text: rgb(0x1D1D1F), soft: rgb(0x6E6E73), fill: rgb(0xEFEFF2), fill2: rgb(0xE3E3E8), line: Col(0x3C3C43, 0.13), track: rgb(0xE4E4E9), shadow: 0.34, edge: Col(0x000000, 0.05), link: rgb(0x0066CC) };
pub const DARK: Theme = Theme { page: rgb(0x161618), card: rgb(0x242426), text: rgb(0xF5F5F7), soft: rgb(0xA0A0A6), fill: rgb(0x363639), fill2: rgb(0x444448), line: Col(0xFFFFFF, 0.10), track: rgb(0x48484C), shadow: 0.62, edge: Col(0xFFFFFF, 0.10), link: rgb(0x4DA3FF) };
pub const GREEN: Col = rgb(0x34C759); pub const RED: Col = rgb(0xFF3B30); const AMBER: Col = rgb(0xFF9F0A); pub const BLUE: Col = rgb(0x0071E3);

const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
pub fn dark_apps() -> bool { reg_dword(HKEY_CURRENT_USER, PERSONALIZE, "AppsUseLightTheme") == Some(0) }
fn dark_bar() -> bool { reg_dword(HKEY_CURRENT_USER, PERSONALIZE, "SystemUsesLightTheme").unwrap_or(0) == 0 }
pub fn motion() -> bool { let mut b = BOOL(1); unsafe { let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut b as *mut _ as _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)); } b.as_bool() }

// ---------------------------------------------------------------- state

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act { Close, Settings, Main, Reset, Log, Toggle(Opt), FixAll, Radio, ClearLog, Credits }
#[derive(Clone, Copy)]
struct Hot { at: R, act: Act, rad: f32 }

const CARD: R = r(44.0, 36.0, 344.0, 392.0);
const CARD_WIN: (f32, f32) = (432.0, 480.0);
const SET_W: f32 = 480.0;

struct Card { wnd: HWND, surf: Option<Surface>, scale: f32, pos: POINT, open: bool, opened: Instant, closing: Option<Instant>, auto: bool, touched: Instant, hero: f32, hot: Vec<Hot>, over: Option<Act>, tracking: bool }
struct Panel { wnd: HWND, surf: Option<Surface>, scale: f32, scroll: f32, height: f32, hot: Vec<Hot>, over: Option<Act>, down: Option<Act>, focus: Option<usize>, keys: bool, knobs: [f32; 9], tracking: bool, view_h: f32 }
struct App { main: HWND, inst: HINSTANCE, g: Gfx, s: Snapshot, shared: Arc<Mutex<Snapshot>>, tx: Sender<Cmd>, card: Card, set: Panel, last: Instant, tray_added: bool, taskbar_msg: u32, icon: HICON, card_closed_at: u64 }

thread_local! { static APP: RefCell<Option<App>> = const { RefCell::new(None) }; }
/// Windows can call back into a window while it is still handling something else. When that
/// happens the inner call is skipped rather than touching half-updated state.
fn with<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> { APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f))) }

fn on(s: &Snapshot, o: Opt) -> bool { let c = &s.set; match o { Opt::Keep => c.keep, Opt::Unfreeze => c.unfreeze && c.keep, Opt::Reconnect => c.reconnect, Opt::Mic => c.mic, Opt::Switch => c.switch, Opt::Card => c.card, Opt::Awake => s.awake, Opt::Plain => s.plain, Opt::Startup => s.startup } }
const OPTS: [Opt; 9] = [Opt::Keep, Opt::Unfreeze, Opt::Reconnect, Opt::Awake, Opt::Plain, Opt::Mic, Opt::Switch, Opt::Card, Opt::Startup];

fn status_text(s: &Snapshot) -> String {
    if let (Status::Connected, None, Some(u)) = (s.status, s.note, &s.mic_user) { return format!("{} is using the mic", u.chars().take(24).collect::<String>()); }
    plain_status(s).into()
}
fn plain_status(s: &Snapshot) -> &'static str {
    if let Some(n) = s.note { return n; }
    if s.radio_busy { return "Restarting Bluetooth\u{2026}"; }
    match s.status { Status::NoDevice => "Not paired with this PC", Status::RadioOff => "Bluetooth is off", Status::Connected => "Connected", Status::Connecting => "Connecting\u{2026}", Status::Reconnecting => "Reconnecting\u{2026}", Status::Disconnected => if s.in_case { "In the case" } else { "Not connected" } }
}
fn main_label(s: &Snapshot) -> &'static str { match s.status { Status::NoDevice | Status::RadioOff => "Open Bluetooth settings", Status::Connected => "Disconnect", _ => "Connect" } }
fn busy(s: &Snapshot) -> bool { matches!(s.status, Status::Connecting) || s.radio_busy }
fn hero_target(s: &Snapshot) -> f32 { if matches!(s.status, Status::Connected | Status::Reconnecting) { 1.0 } else { 0.0 } }

// ---------------------------------------------------------------- drawing pieces

fn battery(g: &Gfx, t: &Theme, x: f32, y: f32, c: Option<Cell>) {
    g.outline(r(x + 0.5, y + 0.5, 23.0, 11.0), 3.6, 1.0, t.soft.a(0.55));
    g.rect(r(x + 25.0, y + 4.0, 1.6, 4.0), 0.8, t.soft.a(0.55));
    if let Some(c) = c {
        let col = if c.charging { GREEN } else if c.pct <= 10 { RED } else if c.pct <= 20 { AMBER } else { t.text };
        g.rect(r(x + 2.0, y + 2.0, (20.0 * c.pct as f32 / 100.0).max(2.5), 8.0), 2.2, col);
        if c.charging { // a small bolt beside the cell
            let (bx, by) = (x + 32.5, y + 6.0);
            g.line((bx + 1.3, by - 4.6), (bx - 1.7, by + 0.6), 1.5, GREEN); g.line((bx - 1.7, by + 0.6), (bx + 1.7, by - 0.6), 1.5, GREEN); g.line((bx + 1.7, by - 0.6), (bx - 1.3, by + 4.6), 1.5, GREEN);
        }
    }
}
fn cells(s: &Snapshot) -> Vec<(&'static str, Option<Cell>)> {
    let b = s.battery;
    if s.kind == Kind::Headphones { vec![("Battery", b.left.or(b.right))] } else { vec![("Left", b.left), ("Right", b.right), ("Case", b.case)] }
}
fn pct(c: Option<Cell>) -> String { c.map_or("\u{2013}".into(), |c| format!("{}%", c.pct)) }

pub fn hero(g: &Gfx, a: Art, at: R, pos: f32, dim: f32, keep: bool) {
    let n = frames(a).len(); let f = pos.clamp(0.0, 1.0) * (n.saturating_sub(1)) as f32;
    let (i, k) = (f.floor() as usize, f.fract());
    g.art(a, i, at, dim, keep);
    if k > 0.02 && i + 1 < n { g.art(a, i + 1, at, k * dim, keep); }
}

fn draw_card(g: &Gfx, s: &Snapshot, t: &Theme, over: Option<Act>, pos: f32, hot: &mut Vec<Hot>) {
    let c = CARD; hot.clear();
    g.shadow(c, 28.0, 36.0, t.shadow);
    g.rect(c, 28.0, t.card); g.outline(r(c.x + 0.25, c.y + 0.25, c.w - 0.5, c.h - 0.5), 27.75, 0.5, t.edge);
    // close, and the way into settings
    let x = r(c.x + c.w - 44.0, c.y + 16.0, 28.0, 28.0); let m = r(c.x + 16.0, c.y + 16.0, 28.0, 28.0);
    for (b, a) in [(x, Act::Close), (m, Act::Settings)] { g.dot(b.x + 14.0, b.y + 14.0, 14.0, if over == Some(a) { t.fill2 } else { t.fill }); hot.push(Hot { at: b.grow(4.0), act: a, rad: 18.0 }); }
    let (cx, cy) = (x.x + 14.0, x.y + 14.0);
    g.line((cx - 4.0, cy - 4.0), (cx + 4.0, cy + 4.0), 2.0, t.soft); g.line((cx + 4.0, cy - 4.0), (cx - 4.0, cy + 4.0), 2.0, t.soft);
    for i in -1..=1 { g.dot(m.x + 14.0 + i as f32 * 5.5, m.y + 14.0, 1.7, t.soft); }
    // name and state
    let none = s.status == Status::NoDevice;
    g.text(if none { "No AirPods yet" } else { &s.name }, c.x + 52.0, c.y + 17.0, c.w - 104.0, 20.0, Weight::Bold, Align::Center, t.text);
    g.text(&status_text(s), c.x + 24.0, c.y + 47.0, c.w - 48.0, 13.0, Weight::Regular, Align::Center, t.soft);
    // picture
    let dim = if s.status == Status::Connected || frames(s.art).len() > 1 { 1.0 } else { 0.55 };
    // a closed case is shorter, so it sits a little higher and settles as the lid opens
    let lift = if matches!(s.art, Art::Four | Art::Pro | Art::Buds) { let k = 1.0 - pos.clamp(0.0, 1.0); 30.0 * k * k * (3.0 - 2.0 * k) } else { 0.0 };
    hero(g, s.art, r(c.x + 4.0, c.y + 66.0 - lift, 336.0, 210.0), pos, dim, false);
    // battery
    if none {
        g.text("Open the case, put them in pairing mode,", c.x + 16.0, c.y + 280.0, c.w - 32.0, 13.0, Weight::Regular, Align::Center, t.soft);
        g.text("then add them in Windows.", c.x + 16.0, c.y + 298.0, c.w - 32.0, 13.0, Weight::Regular, Align::Center, t.soft);
    } else {
        let list = cells(s); let w = 88.0; let mut px = c.x + (c.w - w * list.len() as f32) / 2.0;
        for (name, v) in list {
            g.text(name, px, c.y + 277.0, w, 12.0, Weight::Regular, Align::Center, t.soft);
            let label = pct(v); let tw = g.width(&label, 15.0, Weight::Bold); let total = tw + 6.0 + 27.0; let sx = px + (w - total) / 2.0;
            g.text(&label, sx, c.y + 294.0, tw + 4.0, 15.0, Weight::Bold, Align::Left, t.text);
            battery(g, t, sx + tw + 6.0, c.y + 298.0, v);
            px += w;
        }
    }
    let mut b = r(c.x + 16.0, c.y + c.h - 60.0, c.w - 32.0, 44.0); let off = busy(s);
    if s.status == Status::Connected {
        b.w = (b.w - 10.0) / 2.0; let q = r(b.x + b.w + 10.0, b.y, b.w, b.h);
        g.rect(q, 14.0, if over == Some(Act::Reset) { t.fill2 } else { t.fill }.a(if off { 0.45 } else { 1.0 }));
        g.text("Reset sound", q.x, q.y + 12.0, q.w, 15.0, Weight::Medium, Align::Center, t.text);
        if !off { hot.push(Hot { at: q, act: Act::Reset, rad: 14.0 }); }
    }
    let primary = matches!(s.status, Status::Disconnected | Status::Connecting | Status::NoDevice | Status::RadioOff | Status::Reconnecting);
    let (bg, fg) = if primary { (if over == Some(Act::Main) && !off { blend(BLUE, rgb(0), 0.10) } else { BLUE }, rgb(0xFFFFFF)) } else { (if over == Some(Act::Main) { t.fill2 } else { t.fill }, t.text) };
    g.rect(b, 14.0, bg.a(if off { 0.45 } else { 1.0 }));
    g.text(main_label(s), b.x, b.y + 12.0, b.w, 15.0, Weight::Medium, Align::Center, fg);
    if !off { hot.push(Hot { at: b, act: Act::Main, rad: 14.0 }); }
}

fn when(e: &Entry) -> String {
    let n = local(); let (y, mo, d, h, mi) = (e.when[0], e.when[1], e.when[2], e.when[3], e.when[4]);
    let clock = format!("{}:{:02} {}", if h % 12 == 0 { 12 } else { h % 12 }, mi, if h < 12 { "AM" } else { "PM" });
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    if (y, mo, d) == (n.wYear, n.wMonth, n.wDay) { format!("Today, {clock}") } else { format!("{} {}, {clock}", M[(mo.clamp(1, 12) - 1) as usize], d) }
}
fn what(e: &Entry) -> (&'static str, String) {
    let t = match e.cause { Cause::LinkLost => if e.weak { "Weak signal, connection lost" } else { "Connection lost" }, Cause::Froze => "Sound froze", Cause::NoSound => "Connected without sound", Cause::NoMic => "Microphone didn\u{2019}t come up" };
    let b = if e.open { "Working on it".into() } else { match e.back_ms { Some(0) => "Fixed".into(), Some(ms) if ms < 60_000 => format!("Back in {} s", ms.div_ceil(1000)), Some(ms) => format!("Back in {} min", ms.div_ceil(60_000)), None => "Didn\u{2019}t come back".into() } };
    (t, b)
}

/// Lays out and draws the settings page. Returns its full height.
fn draw_settings(g: &Gfx, s: &Snapshot, t: &Theme, p: &Panel, hot: &mut Vec<Hot>) -> f32 {
    hot.clear();
    let (x, w) = (20.0, SET_W - 40.0); let mut y = 20.0 - p.scroll;
    let over = |a: Act| p.over == Some(a);
    // the buds
    g.rect(r(x, y, w, 116.0), 18.0, t.card);
    g.art(s.art, frames(s.art).len().saturating_sub(1), r(x + 6.0, y + 11.0, 150.0, 93.75), if s.status == Status::Connected { 1.0 } else { 0.5 }, true);
    let tx = x + 162.0; let none = s.status == Status::NoDevice;
    g.text(if none { "No AirPods yet" } else { &s.name }, tx, y + 17.0, w - 178.0, 17.0, Weight::Bold, Align::Left, t.text);
    g.text(&status_text(s), tx, y + 41.0, w - 178.0, 13.0, Weight::Regular, Align::Left, t.soft);
    let label = main_label(s); let bw = g.width(label, 13.0, Weight::Medium) + 28.0; let b = r(tx, y + 69.0, bw, 30.0);
    let go = s.status != Status::Connected; let off = busy(s);
    g.rect(b, 15.0, (if go { if over(Act::Main) { blend(BLUE, rgb(0), 0.10) } else { BLUE } } else if over(Act::Main) { t.fill2 } else { t.fill }).a(if off { 0.45 } else { 1.0 }));
    g.text(label, b.x, b.y + 6.5, b.w, 13.0, Weight::Medium, Align::Center, if go { rgb(0xFFFFFF) } else { t.text });
    if !off { hot.push(Hot { at: b, act: Act::Main, rad: 15.0 }); }
    if let (Some(low), false) = (s.battery.lowest(), none) { let l = format!("{low}%"); let lw = g.width(&l, 13.0, Weight::Medium); battery(g, t, x + w - 16.0 - 27.0, y + 78.0, Some(Cell { pct: low, charging: false })); g.text(&l, x + w - 16.0 - 27.0 - 7.0 - lw, y + 75.5, lw + 4.0, 13.0, Weight::Medium, Align::Left, t.text); }
    y += 116.0;

    let head = |y: &mut f32, s: &str| { *y += 26.0; g.text(s, x + 16.0, *y, w - 32.0, 15.0, Weight::Bold, Align::Left, t.text); *y += 28.0; };
    type Row<'a> = (Opt, &'a str, &'a str);
    let group = |y: &mut f32, rows: &[Row], hot: &mut Vec<Hot>| {
        let tw = w - 32.0 - 62.0;
        let hs: Vec<f32> = rows.iter().map(|q| if q.2.is_empty() { 48.0 } else { (38.0 + g.para_height(q.2, tw, 12.0) + 11.0).round() }).collect();
        g.rect(r(x, *y, w, hs.iter().sum()), 14.0, t.card);
        for (i, (q, h)) in rows.iter().zip(&hs).enumerate() {
            let live = !(q.0 == Opt::Unfreeze && !s.set.keep) && !(matches!(q.0, Opt::Awake | Opt::Plain) && s.power_busy); let fade = if live { 1.0 } else { 0.42 };
            g.text(q.1, x + 16.0, *y + if q.2.is_empty() { 14.5 } else { 11.5 }, tw, 14.0, Weight::Medium, Align::Left, t.text.a(fade));
            if !q.2.is_empty() { g.para(q.2, x + 16.0, *y + 33.0, tw, 12.0, t.soft.a(fade)); }
            let k = p.knobs[OPTS.iter().position(|o| *o == q.0).unwrap()]; let sw = r(x + w - 16.0 - 44.0, *y + if q.2.is_empty() { 11.0 } else { 13.0 }, 44.0, 26.0);
            g.rect(sw, 13.0, blend(t.track, GREEN, k).a(fade)); let kx = sw.x + 13.0 + 18.0 * k;
            g.dot(kx, sw.y + 14.0, 11.4, Col(0, 0.12)); g.dot(kx, sw.y + 13.0, 11.0, rgb(0xFFFFFF));
            if live { hot.push(Hot { at: r(x, *y, w, *h), act: Act::Toggle(q.0), rad: 14.0 }); }
            *y += h;
            if i + 1 < rows.len() { g.rect(r(x + 16.0, *y - 0.5, w - 16.0, 1.0), 0.0, t.line); }
        }
    };

    head(&mut y, "Dropouts");
    if !s.all_fixed() {
        let b = r(x, y, w, 64.0); g.rect(b, 14.0, if over(Act::FixAll) { blend(BLUE, rgb(0), 0.10) } else { BLUE });
        g.text("Turn on every fix", b.x + 16.0, b.y + 12.0, w - 32.0, 15.0, Weight::Bold, Align::Left, rgb(0xFFFFFF));
        g.text("Windows will ask for permission. Restart your PC afterwards.", b.x + 16.0, b.y + 34.0, w - 32.0, 12.0, Weight::Regular, Align::Left, Col(0xFFFFFF, 0.85));
        hot.push(Hot { at: b, act: Act::FixAll, rad: 14.0 }); y += 76.0;
    }
    group(&mut y, &[
        (Opt::Keep, "Keep the sound link open", "Windows closes it when things go quiet, which cuts off the start of the next sound. Lets go after 5 silent minutes so your PC can sleep."),
        (Opt::Unfreeze, "Restart sound when it freezes", "For when they show as connected but nothing plays."),
        (Opt::Reconnect, "Reconnect after a drop", "Leaves them alone if they\u{2019}re in the case or in use by your phone."),
        (Opt::Awake, "Keep Bluetooth awake", "Stops Windows cutting power to the Bluetooth radio. Needs administrator permission."),
        (Opt::Plain, "Use the simpler sound format", if s.restart { "Restart your PC to finish changing this." } else { "Sends SBC instead of AAC, which some Bluetooth adapters can\u{2019}t keep steady with AirPods. Needs administrator permission and a restart." }),
        (Opt::Mic, "Use the AirPods microphone", if s.mic_blocked { "Windows has their microphone switched off. Turn this off and on again to fix it." } else { "Works in calls and voice chat. While an app is using it, Bluetooth drops the sound to call quality, then goes back to stereo." }),
    ], hot);

    head(&mut y, "General");
    group(&mut y, &[(Opt::Switch, "Play sound through them when they connect", ""), (Opt::Card, "Show the card when they connect", ""), (Opt::Startup, "Start with Windows", "")], hot);

    head(&mut y, "Recent dropouts");
    if !s.log.is_empty() { let cw = g.width("Clear", 13.0, Weight::Medium); let b = r(x + w - 16.0 - cw, y - 27.0, cw + 4.0, 20.0); g.text("Clear", b.x, b.y, b.w, 13.0, Weight::Medium, Align::Left, if over(Act::ClearLog) { t.soft } else { t.link }); hot.push(Hot { at: b.grow(5.0), act: Act::ClearLog, rad: 8.0 }); }
    { let lw = g.width("Open log", 13.0, Weight::Medium); let cw = if s.log.is_empty() { 0.0 } else { g.width("Clear", 13.0, Weight::Medium) + 18.0 }; let b = r(x + w - 16.0 - cw - lw, y - 27.0, lw + 4.0, 20.0); g.text("Open log", b.x, b.y, b.w, 13.0, Weight::Medium, Align::Left, if over(Act::Log) { t.soft } else { t.link }); hot.push(Hot { at: b.grow(5.0), act: Act::Log, rad: 8.0 }); }
    let shown = s.log.iter().take(5).collect::<Vec<_>>(); let h = if shown.is_empty() { 48.0 } else { shown.len() as f32 * 54.0 };
    g.rect(r(x, y, w, h), 14.0, t.card);
    if shown.is_empty() { g.text("None so far.", x + 16.0, y + 15.0, w - 32.0, 14.0, Weight::Regular, Align::Left, t.soft); }
    for (i, e) in shown.iter().enumerate() {
        let ry = y + i as f32 * 54.0; let (a, b) = what(e);
        g.text(a, x + 16.0, ry + 9.0, w - 150.0, 14.0, Weight::Medium, Align::Left, t.text); g.text(&when(e), x + 16.0, ry + 28.0, w - 150.0, 12.0, Weight::Regular, Align::Left, t.soft);
        g.text(&b, x + w - 136.0, ry + 18.0, 120.0, 13.0, Weight::Regular, Align::Right, if e.back_ms.is_some() { t.soft } else { AMBER });
        if i + 1 < shown.len() { g.rect(r(x + 16.0, ry + 53.5, w - 16.0, 1.0), 0.0, t.line); }
    }
    y += h;
    if shown.iter().any(|e| e.weak) { y += 8.0; y += g.para("Weak signal means distance or interference. Moving a USB Bluetooth adapter to a front port, away from USB 3 drives, usually helps.", x + 16.0, y, w - 32.0, 12.0, t.soft); }
    y += 14.0;
    let b = r(x, y, w, 60.0); g.rect(b, 14.0, if over(Act::Radio) && !s.radio_busy { t.fill } else { t.card });
    g.text("Restart Bluetooth", x + 16.0, y + 11.0, w - 32.0, 14.0, Weight::Medium, Align::Left, t.link.a(if s.radio_busy { 0.45 } else { 1.0 }));
    g.text("Last resort. Bluetooth mice and keyboards drop for a few seconds too.", x + 16.0, y + 32.0, w - 32.0, 12.0, Weight::Regular, Align::Left, t.soft);
    if !s.radio_busy { hot.push(Hot { at: b, act: Act::Radio, rad: 14.0 }); }
    y += 60.0 + 18.0;
    g.text(concat!("Earshot ", env!("CARGO_PKG_VERSION"), ". Independent, not made by Apple."), x + 16.0, y, w - 130.0, 12.0, Weight::Regular, Align::Left, t.soft);
    let cw = g.width("Credits", 12.0, Weight::Medium); let b = r(x + w - 16.0 - cw, y, cw + 4.0, 16.0); g.text("Credits", b.x, b.y, b.w, 12.0, Weight::Medium, Align::Left, if over(Act::Credits) { t.soft } else { t.link }); hot.push(Hot { at: b.grow(5.0), act: Act::Credits, rad: 8.0 });
    y += 34.0;
    if let (true, Some(h)) = (p.keys, p.focus.and_then(|i| hot.get(i))) { g.outline(h.at.grow(2.0), h.rad + 2.0, 2.0, BLUE); }
    y + p.scroll
}

// ---------------------------------------------------------------- tray icon

static GLYPH: &[u8; 128 * 128] = include_bytes!("../assets/glyph.a8");
fn tray_glyph(s: &Snapshot) -> Option<HICON> {
    unsafe {
        let n = GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()).max(16); let surf = Surface::new(n, n).ok()?;
        let c = if dark_bar() { rgb(0xFFFFFF) } else { rgb(0x1D1D1F) }.a(if s.status == Status::Connected { 1.0 } else { 0.5 });
        // Shrink the bud's outline to the exact size of the tray, averaging so the edges stay clean.
        let k = 128.0 / n as f32; let px = surf.pixels();
        for y in 0..n as usize { for x in 0..n as usize {
            let (x0, x1, y0, y1) = (x as f32 * k, (x + 1) as f32 * k, y as f32 * k, (y + 1) as f32 * k); let (mut sum, mut area) = (0.0, 0.0);
            for sy in y0 as usize..(y1.ceil() as usize).min(128) { for sx in x0 as usize..(x1.ceil() as usize).min(128) {
                let w = ((sx + 1) as f32).min(x1) - (sx as f32).max(x0); let h = ((sy + 1) as f32).min(y1) - (sy as f32).max(y0); sum += GLYPH[sy * 128 + sx] as f32 * w * h; area += w * h;
            } }
            px[y * n as usize + x] = (((sum / area * 1.12).min(255.0) * c.1) as u32) << 24 | c.0;
        } }
        let mask = CreateBitmap(n, n, 1, 1, None); let bits: Vec<u32> = surf.pixels().to_vec(); let color = CreateBitmap(n, n, 1, 32, Some(bits.as_ptr() as _));
        let i = CreateIconIndirect(&ICONINFO { fIcon: true.into(), hbmMask: mask, hbmColor: color, ..Default::default() }).ok();
        let _ = DeleteObject(mask.into()); let _ = DeleteObject(color.into());
        i
    }
}
const TRAY: u32 = WM_APP + 10;
const PICKED: u32 = WM_USER; // NIN_SELECT
const PICKED_KEY: u32 = WM_USER + 1; // NIN_KEYSELECT
impl App {
    fn theme(&self) -> Theme { if dark_apps() { DARK } else { LIGHT } }
    fn send(&self, c: Cmd) { let _ = self.tx.send(c); }

    fn tray(&mut self) {
        unsafe {
            let mut d = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.main, uID: 1, uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_SHOWTIP, uCallbackMessage: TRAY, ..Default::default() };
            let old = self.icon;
            if let Some(i) = tray_glyph(&self.s) { self.icon = i; }
            d.hIcon = self.icon;
            let mut tip = if self.s.status == Status::NoDevice { "Earshot".to_string() } else { format!("{}\n{}", self.s.name.chars().take(50).collect::<String>(), status_text(&self.s)) };
            if self.s.status == Status::Connected && self.s.battery.any() { tip = format!("{}\n{}", self.s.name.chars().take(50).collect::<String>(), cells(&self.s).iter().filter(|c| c.1.is_some()).map(|c| format!("{} {}", c.0, pct(c.1))).collect::<Vec<_>>().join("  ")); }
            for (i, c) in tip.encode_utf16().take(127).enumerate() { d.szTip[i] = c; }
            if !self.tray_added || !Shell_NotifyIconW(NIM_MODIFY, &d).as_bool() {
                self.tray_added = Shell_NotifyIconW(NIM_ADD, &d).as_bool();
                d.Anonymous.uVersion = NOTIFYICON_VERSION_4; let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
                if self.tray_added { SetTimer(Some(self.main), 5, 4000, None); }
            }
            if !old.is_invalid() && old != self.icon { let _ = DestroyIcon(old); }
        }
    }

    // ------------------------------------------------------------ card

    fn card_open(&mut self, auto: bool) {
        unsafe {
            if self.card.open && self.card.closing.is_none() { self.card.touched = Instant::now(); return; }
            let mon = MonitorFromWindow(FindWindowW(w!("Shell_TrayWnd"), None).unwrap_or_default(), MONITOR_DEFAULTTOPRIMARY);
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() }; let _ = GetMonitorInfoW(mon, &mut mi);
            let (mut dx, mut dy) = (96, 96); let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let k = dx as f32 / 96.0; let c = &mut self.card; let (pw, ph) = ((CARD_WIN.0 * k).round() as i32, (CARD_WIN.1 * k).round() as i32);
            if c.surf.as_ref().map(|s| (s.w, s.h)) != Some((pw, ph)) { c.surf = Surface::new(pw, ph).ok(); }
            c.scale = k;
            c.pos = POINT { x: mi.rcWork.right - ((CARD.x + CARD.w + 14.0) * k) as i32, y: mi.rcWork.bottom - ((CARD.y + CARD.h + 14.0) * k) as i32 };
            c.open = true; c.closing = None; c.opened = Instant::now(); c.touched = Instant::now(); c.auto = auto; c.over = None;
            c.hero = if motion() { 0.0 } else { hero_target(&self.s) };
            self.paint_card();
            let _ = ShowWindow(self.card.wnd, if auto { SW_SHOWNOACTIVATE } else { SW_SHOW });
            if !auto { let _ = SetForegroundWindow(self.card.wnd); }
            SetTimer(Some(self.card.wnd), 1, 10, None); self.last = Instant::now();
            self.send(Watching(true));
        }
    }
    fn card_close(&mut self) { if self.card.open && self.card.closing.is_none() { self.card.closing = Some(Instant::now()); self.last = Instant::now(); unsafe { SetTimer(Some(self.card.wnd), 1, 10, None); } } }
    fn paint_card(&mut self) {
        let t = self.theme(); let calm = !motion(); let c = &mut self.card; let Some(surf) = &c.surf else { return };
        let hot = RefCell::new(std::mem::take(&mut c.hot));
        self.g.draw(surf, c.scale, None, |g| draw_card(g, &self.s, &t, c.over, c.hero, &mut hot.borrow_mut()));
        c.hot = hot.into_inner();
        let (slide, alpha) = if calm { (0.0, 1.0) } else if let Some(x) = c.closing { let k = (x.elapsed().as_secs_f32() / 0.18).min(1.0); (18.0 * k * k, 1.0 - k) } else { let e = c.opened.elapsed().as_secs_f32(); ((1.0 - (e / 0.5).min(1.0)).powi(4) * 44.0, (e / 0.16).min(1.0)) };
        unsafe {
            let pos = POINT { x: c.pos.x, y: c.pos.y + (slide * c.scale).round() as i32 };
            let b = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: (alpha * 255.0) as u8, AlphaFormat: AC_SRC_ALPHA as u8 };
            let _ = GdiFlush();
            let _ = UpdateLayeredWindow(c.wnd, None, Some(&pos), Some(&SIZE { cx: surf.w, cy: surf.h }), Some(surf.dc), Some(&POINT { x: 0, y: 0 }), COLORREF(0), Some(&b), ULW_ALPHA);
        }
    }
    fn card_tick(&mut self) {
        let dt = self.last.elapsed().as_secs_f32().min(0.05); self.last = Instant::now();
        let calm = !motion(); let want = hero_target(&self.s); let before = self.card.hero;
        if calm { self.card.hero = want; } else if self.card.opened.elapsed().as_millis() > 220 { let step = dt / 1.05; self.card.hero += (want - before).clamp(-step * 1.4, step); }
        if let Some(x) = self.card.closing { if calm || x.elapsed().as_millis() > 185 {
            self.card.open = false; self.card.closing = None; self.card_closed_at = now();
            unsafe { let _ = KillTimer(Some(self.card.wnd), 1); let _ = ShowWindow(self.card.wnd, SW_HIDE); }
            self.card.surf = None; self.g.trim(); self.send(Watching(unsafe { IsWindowVisible(self.set.wnd).as_bool() })); return;
        } }
        let moving = self.card.closing.is_some() || self.card.opened.elapsed().as_millis() < 520 || self.card.hero != before;
        if moving { self.paint_card(); } else if self.card.auto && self.card.touched.elapsed().as_secs_f32() > 5.0 && !self.card.tracking { self.card_close(); }
        else { unsafe { SetTimer(Some(self.card.wnd), 1, if self.card.auto { 200 } else { 1000 }, None); } }
    }

    // ------------------------------------------------------------ settings

    fn set_open(&mut self) {
        unsafe {
            let p = &mut self.set;
            for (i, o) in OPTS.iter().enumerate() { p.knobs[i] = on(&self.s, *o) as u8 as f32; }
            if !IsWindowVisible(p.wnd).as_bool() {
                p.scroll = 0.0; p.keys = false; p.focus = None;
                let mut pt = POINT::default(); let _ = GetCursorPos(&mut pt); let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
                let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() }; let _ = GetMonitorInfoW(mon, &mut mi);
                let (mut dx, mut dy) = (96, 96); let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy); let k = dx as f32 / 96.0; p.scale = k;
                let area = mi.rcWork; let mut rc = RECT { left: 0, top: 0, right: (SET_W * k) as i32, bottom: ((760.0 * k) as i32).min((area.bottom - area.top) * 9 / 10) };
                let _ = AdjustWindowRectExForDpi(&mut rc, WINDOW_STYLE(GetWindowLongW(p.wnd, GWL_STYLE) as u32), false, WINDOW_EX_STYLE(0), dx);
                let (ww, wh) = (rc.right - rc.left, rc.bottom - rc.top);
                let _ = SetWindowPos(p.wnd, None, (area.left + area.right - ww) / 2, (area.top + area.bottom - wh) / 2, ww, wh, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            let wnd = p.wnd; self.frame_colors(); let _ = ShowWindow(wnd, SW_SHOW); if IsIconic(wnd).as_bool() { let _ = ShowWindow(wnd, SW_RESTORE); } let _ = SetForegroundWindow(wnd);
            let _ = InvalidateRect(Some(wnd), None, false); self.send(Watching(true));
        }
    }
    fn frame_colors(&self) { unsafe {
        let dark = BOOL(dark_apps() as i32); let c = self.theme().page.0; let bgr = ((c & 255) << 16) | (c & 0xFF00) | (c >> 16);
        let _ = DwmSetWindowAttribute(self.set.wnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4); let _ = DwmSetWindowAttribute(self.set.wnd, DWMWA_CAPTION_COLOR, &bgr as *const _ as _, 4);
    } }
    fn paint_set(&mut self, dc: HDC) {
        let mut rc = RECT::default(); unsafe { let _ = GetClientRect(self.set.wnd, &mut rc); }
        if rc.right < 1 || rc.bottom < 1 { return; }
        if self.set.surf.as_ref().map(|s| (s.w, s.h)) != Some((rc.right, rc.bottom)) { self.set.surf = Surface::new(rc.right, rc.bottom).ok(); }
        let t = self.theme(); let hot = RefCell::new(vec![]); let height = std::cell::Cell::new(0.0);
        self.set.view_h = rc.bottom as f32 / self.set.scale;
        if self.set.height > 0.0 { self.set.scroll = self.set.scroll.clamp(0.0, (self.set.height - self.set.view_h).max(0.0)); }
        let p = &self.set; let Some(surf) = &p.surf else { return };
        self.g.draw(surf, p.scale, Some(t.page), |g| {
            let h = draw_settings(g, &self.s, &t, p, &mut hot.borrow_mut()); height.set(h);
            if h > p.view_h + 1.0 { let bar = (p.view_h * p.view_h / h).max(36.0); let at = p.scroll / (h - p.view_h) * (p.view_h - bar - 8.0) + 4.0; g.rect(r(SET_W - 9.0, at, 4.0, bar), 2.0, t.soft.a(0.35)); }
        });
        unsafe { let _ = BitBlt(dc, 0, 0, surf.w, surf.h, Some(surf.dc), 0, 0, SRCCOPY); }
        self.set.hot = hot.into_inner(); self.set.height = height.get();
    }
    fn set_redraw(&self) { unsafe { let _ = InvalidateRect(Some(self.set.wnd), None, false); } }
    fn scroll_by(&mut self, d: f32) { self.set.scroll = (self.set.scroll + d).clamp(0.0, (self.set.height - self.set.view_h).max(0.0)); self.set_redraw(); }
    fn knob_tick(&mut self) {
        let mut moving = false; let calm = !motion();
        for (i, o) in OPTS.iter().enumerate() { let t = on(&self.s, *o) as u8 as f32; let k = &mut self.set.knobs[i]; if calm || (t - *k).abs() < 0.01 { *k = t; } else { *k += (t - *k) * 0.26; moving = true; } }
        self.set_redraw(); if !moving { unsafe { let _ = KillTimer(Some(self.set.wnd), 2); } }
    }

    fn act(&mut self, a: Act) {
        match a {
            Act::Close => self.card_close(),
            Act::Settings => { self.card_close(); self.set_open(); }
            Act::Reset => self.send(ResetSound),
            Act::Log => open(&log_path().to_string_lossy()),
            Act::Main => match self.s.status { Status::NoDevice | Status::RadioOff => open("ms-settings:bluetooth"), Status::Connected => self.send(Disconnect), _ => self.send(Connect) },
            Act::Toggle(o) => { let v = !on(&self.s, o); self.preview(o, v); self.send(Set(o, v)); }
            Act::FixAll => self.send(FixAll), Act::Radio => self.send(RestartRadio), Act::ClearLog => self.send(ClearLog),
            Act::Credits => { let p = std::env::temp_dir().join("Earshot credits.txt"); if std::fs::write(&p, include_str!("../CREDITS.txt").replace("\r\n", "\n").replace('\n', "\r\n")).is_ok() { open(&p.to_string_lossy()); } }
        }
    }
    /// Move the switch right away; the engine confirms (or corrects) it a moment later.
    fn preview(&mut self, o: Opt, v: bool) {
        let c: &mut Settings = &mut self.s.set;
        match o { Opt::Keep => c.keep = v, Opt::Unfreeze => c.unfreeze = v, Opt::Reconnect => c.reconnect = v, Opt::Mic => c.mic = v, Opt::Switch => c.switch = v, Opt::Card => c.card = v, Opt::Startup => self.s.startup = v, Opt::Awake | Opt::Plain => self.s.power_busy = true }
        unsafe { SetTimer(Some(self.set.wnd), 2, 10, None); }
    }
    fn refresh(&mut self) {
        let new = self.shared.lock().unwrap().clone(); let tray = (new.status, &new.name, new.battery, new.note, &new.mic_user) != (self.s.status, &self.s.name, self.s.battery, self.s.note, &self.s.mic_user);
        self.s = new; if tray { self.tray(); }
        if self.card.open { self.paint_card(); unsafe { SetTimer(Some(self.card.wnd), 1, 10, None); } self.last = Instant::now(); }
        unsafe { if IsWindowVisible(self.set.wnd).as_bool() { SetTimer(Some(self.set.wnd), 2, 10, None); } }
    }
}
pub fn open(what: &str) { let v = wide(what); unsafe { ShellExecuteW(None, w!("open"), PCWSTR(v.as_ptr()), None, None, SW_SHOWNORMAL); } }

fn menu(wnd: HWND) {
    // Built and shown without holding the app state: the menu runs its own message loop.
    let Some((label, dark_off, up, mic, none)) = with(|a| (main_label(&a.s), busy(&a.s), a.s.status == Status::Connected, a.s.set.mic, a.s.status == Status::NoDevice)) else { return };
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let l = wide(label); let _ = AppendMenuW(m, if dark_off { MF_STRING | MF_GRAYED } else { MF_STRING }, 1, PCWSTR(l.as_ptr()));
        let _ = AppendMenuW(m, if up && !dark_off { MF_STRING } else { MF_STRING | MF_GRAYED }, 4, w!("Reset sound"));
        let _ = AppendMenuW(m, if none { MF_STRING | MF_GRAYED } else if mic { MF_STRING | MF_CHECKED } else { MF_STRING }, 5, w!("Use the microphone")); let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(m, MF_STRING, 2, w!("Settings\u{2026}")); let _ = AppendMenuW(m, MF_SEPARATOR, 0, None); let _ = AppendMenuW(m, MF_STRING, 3, w!("Quit Earshot"));
        let mut p = POINT::default(); let _ = GetCursorPos(&mut p); let _ = SetForegroundWindow(wnd);
        let c = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, p.x, p.y, None, wnd, None).0; let _ = DestroyMenu(m);
        match c { 1 => { with(|a| a.act(Act::Main)); } 2 => { with(|a| a.set_open()); } 4 => { with(|a| a.act(Act::Reset)); } 5 => { with(|a| a.act(Act::Toggle(Opt::Mic))); } 3 => { let _ = DestroyWindow(wnd); } _ => {} }
    }
}

pub const fn lo(l: LPARAM) -> i32 { (l.0 & 0xFFFF) as i16 as i32 }
pub const fn hi(l: LPARAM) -> i32 { ((l.0 >> 16) & 0xFFFF) as i16 as i32 }
pub fn track(h: HWND) { unsafe { let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 }); } }
pub const SHOW: u32 = WM_APP + 11;

unsafe extern "system" fn main_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        WM_STATE => { with(|a| a.refresh()); }
        WM_CARD => { with(|a| { a.refresh(); if !IsWindowVisible(a.set.wnd).as_bool() || IsIconic(a.set.wnd).as_bool() { a.card_open(true); } }); }
        // Explorer needs a moment to list a new icon before it can be moved out from behind the arrow.
        // Done once only: hiding it again afterwards is respected.
        WM_TIMER if wp.0 == 5 => { let _ = KillTimer(Some(h), 5); with(|a| if !a.s.set.pinned && pin_tray_icon() {
            let d = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: h, uID: 1, ..Default::default() }; let _ = Shell_NotifyIconW(NIM_DELETE, &d); a.tray_added = false; a.s.set.pinned = true; a.tray(); a.send(Pinned);
        }); }
        SHOW => { with(|a| a.set_open()); }
        TRAY => match (lp.0 & 0xFFFF) as u32 {
            // Clicking the icon while the card is up closes it; the click already took the focus away.
            PICKED | PICKED_KEY => { with(|a| if a.card.open || now() - a.card_closed_at < 250 { a.card_close() } else { a.refresh(); a.card_open(false) }); }
            WM_CONTEXTMENU => menu(h),
            _ => {}
        },
        WM_POWERBROADCAST if wp.0 as u32 == PBT_APMRESUMEAUTOMATIC => { with(|a| a.send(Woke)); return LRESULT(1); }
        WM_DEVICECHANGE => { with(|a| a.send(Refresh)); }
        WM_SETTINGCHANGE | WM_DPICHANGED => { with(|a| { a.tray(); a.frame_colors(); a.set_redraw(); if a.card.open { a.paint_card(); } }); }
        WM_DESTROY => {
            with(|a| { a.send(Quit); let d = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: h, uID: 1, ..Default::default() }; let _ = Shell_NotifyIconW(NIM_DELETE, &d); });
            PostQuitMessage(0);
        }
        _ => { if with(|a| if m == a.taskbar_msg && m != 0 { a.tray_added = false; a.tray(); true } else { false }) == Some(true) { return LRESULT(0); } return DefWindowProcW(h, m, wp, lp); }
    }
    LRESULT(0)
}

unsafe extern "system" fn card_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        WM_TIMER => { with(|a| a.card_tick()); }
        WM_MOUSEMOVE | WM_LBUTTONUP => { with(|a| {
            let k = a.card.scale; let (x, y) = (lo(lp) as f32 / k, hi(lp) as f32 / k); let o = a.card.hot.iter().find(|q| q.at.has(x, y)).map(|q| q.act);
            if !a.card.tracking { a.card.tracking = true; track(h); }
            if o != a.card.over { a.card.over = o; a.paint_card(); }
            if m == WM_LBUTTONUP { if let Some(o) = o { a.card.auto = false; a.act(o); } }
        }); }
        WM_MOUSELEAVE => { with(|a| { a.card.tracking = false; a.card.touched = Instant::now(); a.card.over = None; a.paint_card(); }); }
        WM_SETCURSOR => { SetCursor(LoadCursorW(None, IDC_ARROW).ok()); return LRESULT(1); }
        WM_ACTIVATE if wp.0 & 0xFFFF == 0 => { with(|a| if a.card.open { a.card_close() }); }
        WM_KEYDOWN => { with(|a| match VIRTUAL_KEY(wp.0 as u16) { VK_ESCAPE => a.card_close(), VK_RETURN | VK_SPACE if !busy(&a.s) => a.act(Act::Main), _ => {} }); }
        WM_MOUSEACTIVATE => return LRESULT(MA_ACTIVATE as isize),
        _ => return DefWindowProcW(h, m, wp, lp),
    }
    LRESULT(0)
}

unsafe extern "system" fn set_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        WM_PAINT => { let mut ps = PAINTSTRUCT::default(); let dc = BeginPaint(h, &mut ps); let drawn = with(|a| a.paint_set(dc)).is_some(); let _ = EndPaint(h, &ps); if !drawn { SetTimer(Some(h), 2, 50, None); } }
        WM_ERASEBKGND => return LRESULT(1),
        WM_TIMER => { with(|a| a.knob_tick()); }
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => { with(|a| {
            let k = a.set.scale; let (x, y) = (lo(lp) as f32 / k, hi(lp) as f32 / k); let o = a.set.hot.iter().rev().find(|q| q.at.has(x, y)).map(|q| q.act);
            if !a.set.tracking { a.set.tracking = true; track(h); }
            if o != a.set.over { a.set.over = o; a.set_redraw(); }
            if m == WM_LBUTTONDOWN { a.set.down = o; a.set.keys = false; SetCapture(h); }
            if m == WM_LBUTTONUP { let _ = ReleaseCapture(); if let (Some(o), true) = (o, o == a.set.down) { a.act(o); } a.set.down = None; }
        }); }
        WM_MOUSELEAVE => { with(|a| { a.set.tracking = false; a.set.over = None; a.set_redraw(); }); }
        WM_MOUSEWHEEL => { with(|a| a.scroll_by(-(((wp.0 >> 16) & 0xFFFF) as i16 as f32) * 0.75)); }
        WM_KEYDOWN => { with(|a| {
            let n = a.set.hot.len(); let page = a.set.view_h * 0.85;
            match VIRTUAL_KEY(wp.0 as u16) {
                VK_TAB if n > 0 => {
                    let back = GetKeyState(VK_SHIFT.0 as i32) < 0; a.set.keys = true;
                    let i = match a.set.focus { None => if back { n - 1 } else { 0 }, Some(i) => (i + if back { n - 1 } else { 1 }) % n }; a.set.focus = Some(i);
                    let q = a.set.hot[i].at; if q.y < 12.0 { a.scroll_by(q.y - 20.0) } else if q.y + q.h > a.set.view_h - 12.0 { a.scroll_by(q.y + q.h - a.set.view_h + 20.0) } a.set_redraw();
                }
                VK_SPACE | VK_RETURN if a.set.keys => { if let Some(q) = a.set.focus.and_then(|i| a.set.hot.get(i)).map(|q| q.act) { a.act(q) } }
                VK_DOWN => a.scroll_by(48.0), VK_UP => a.scroll_by(-48.0), VK_NEXT => a.scroll_by(page), VK_PRIOR => a.scroll_by(-page), VK_HOME => a.scroll_by(-1e6), VK_END => a.scroll_by(1e6),
                VK_ESCAPE => { let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)); }
                _ => {}
            }
        }); }
        WM_DPICHANGED => { with(|a| a.set.scale = (wp.0 & 0xFFFF) as f32 / 96.0); let q = &*(lp.0 as *const RECT); let _ = SetWindowPos(h, None, q.left, q.top, q.right - q.left, q.bottom - q.top, SWP_NOZORDER | SWP_NOACTIVATE); with(|a| a.set_redraw()); }
        WM_SIZE => { with(|a| a.set_redraw()); }
        WM_GETMINMAXINFO => { // only the height can be changed
            let mut q = RECT::default(); let _ = GetWindowRect(h, &mut q); let i = &mut *(lp.0 as *mut MINMAXINFO);
            if let Some(k) = with(|a| a.set.scale) { let mut c = RECT { left: 0, top: 0, right: (SET_W * k) as i32, bottom: 0 }; let _ = AdjustWindowRectExForDpi(&mut c, WINDOW_STYLE(GetWindowLongW(h, GWL_STYLE) as u32), false, WINDOW_EX_STYLE(0), (k * 96.0) as u32); let w = c.right - c.left; i.ptMinTrackSize = POINT { x: w, y: (380.0 * k) as i32 }; i.ptMaxTrackSize.x = w; }
        }
        WM_CLOSE => { let _ = ShowWindow(h, SW_HIDE); with(|a| { a.set.surf = None; a.send(Watching(a.card.open)); }); }
        _ => return DefWindowProcW(h, m, wp, lp),
    }
    LRESULT(0)
}

pub fn run(shared: Arc<Mutex<Snapshot>>, tx: Sender<Cmd>, quiet: bool, start: impl FnOnce(HWND)) -> Result<()> {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None)?.into(); let icon = LoadIconW(Some(inst), PCWSTR(1 as _)).unwrap_or_default(); let arrow = LoadCursorW(None, IDC_ARROW)?;
        for (n, p) in [(w!("EarshotMain"), main_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT), (w!("EarshotCard"), card_proc), (w!("EarshotSettings"), set_proc)] {
            RegisterClassExW(&WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(p), hInstance: inst, hIcon: icon, hCursor: arrow, lpszClassName: n, ..Default::default() });
        }
        let g = Gfx::new()?;
        let main = CreateWindowExW(WS_EX_TOOLWINDOW, w!("EarshotMain"), w!("Earshot"), WS_POPUP, 0, 0, 0, 0, None, None, Some(inst), None)?;
        let card = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, w!("EarshotCard"), w!("AirPods"), WS_POPUP, 0, 0, 10, 10, None, None, Some(inst), None)?;
        let set = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EarshotSettings"), w!("Earshot"), WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_THICKFRAME, 0, 0, 480, 760, None, None, Some(inst), None)?;
        let t = Instant::now();
        let first = shared.lock().unwrap().clone();
        let app = App {
            main, inst, g, s: first, shared, tx, last: t, tray_added: false, taskbar_msg: RegisterWindowMessageW(w!("TaskbarCreated")), icon: HICON::default(), card_closed_at: 0,
            card: Card { wnd: card, surf: None, scale: 1.0, pos: POINT::default(), open: false, opened: t, closing: None, auto: false, touched: t, hero: 0.0, hot: vec![], over: None, tracking: false },
            set: Panel { wnd: set, surf: None, scale: 1.0, scroll: 0.0, height: 0.0, hot: vec![], over: None, down: None, focus: None, keys: false, knobs: [0.0; 9], tracking: false, view_h: 0.0 },
        };
        let _ = app.inst;
        APP.with(|a| *a.borrow_mut() = Some(app));
        start(main);
        with(|a| { a.tray(); if !quiet { a.set_open(); } });
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 { let _ = TranslateMessage(&m); DispatchMessageW(&m); }
        APP.with(|a| *a.borrow_mut() = None);
        Ok(())
    }
}

/// Draws every screen to files, for checking the look without hardware.
#[cfg(feature = "demo")]
pub fn shots(dir: &str) -> Result<()> {
    let g = Gfx::new()?; let k = 1.5;
    let cell = |p, c| Some(Cell { pct: p, charging: c });
    let base = Snapshot { status: Status::Connected, name: "My AirPods Pro".into(), art: Art::Pro, battery: Battery { left: cell(80, false), right: cell(90, false), case: cell(60, true) }, startup: true, ..Default::default() };
    let save = |n: &str, s: &Surface, page: Option<u32>| {
        let mut o = format!("P6\n{} {}\n255\n", s.w, s.h).into_bytes();
        for p in s.pixels().iter() { let a = *p >> 24; for q in [16, 8, 0] { let v = (*p >> q) & 255; o.push(page.map_or(v, |b| (v + ((b >> q) & 255) * (255 - a) / 255).min(255)) as u8); } }
        let _ = std::fs::write(format!("{dir}/{n}.ppm"), o);
    };
    // the tray icon as Windows would draw it, at each size
    let f = Surface::new(320, 72)?; let state = [base.clone(), Snapshot { status: Status::Disconnected, ..base.clone() }];
    f.pixels().fill(0xFF20_2020);
    for (i, s) in state.iter().enumerate() { if let Some(h) = tray_glyph(s) { unsafe { for (j, n) in [16, 24, 32, 48].into_iter().enumerate() { let _ = DrawIconEx(f.dc, 8 + i as i32 * 160 + j as i32 * 36, 12, h, n, n, 0, None, DI_NORMAL); } } } }
    save("tray", &f, None);
    crate::install::shots(&g, k, &save)?;
    let mut set = Panel { wnd: HWND::default(), surf: None, scale: k, scroll: 0.0, height: 0.0, hot: vec![], over: None, down: None, focus: None, keys: false, knobs: [0.0; 9], tracking: false, view_h: 0.0 };
    let log = vec![
        Entry { when: [2026, 12, 27, 19, 42], cause: Cause::LinkLost, back_ms: Some(4200), open: false, weak: true },
        Entry { when: [2026, 12, 27, 18, 5], cause: Cause::Froze, back_ms: Some(6800), open: false, weak: false },
        Entry { when: [2026, 12, 26, 9, 30], cause: Cause::LinkLost, back_ms: None, open: false, weak: false }];
    for (tn, t, bg) in [("light", LIGHT, 0xC9D3DE), ("dark", DARK, 0x2B3440)] {
        let mk = |a: Art, n: &str, st| Snapshot { art: a, name: n.into(), status: st, ..base.clone() };
        let low = Snapshot { battery: Battery { left: cell(10, false), right: cell(20, false), case: None }, ..mk(Art::Four, "AirPods 4", Status::Connected) };
        let max = Snapshot { kind: Kind::Headphones, ..mk(Art::Max, "AirPods Max", Status::Connected) };
        for (n, s, pos) in [("pro", base.clone(), 1.0), ("pro_mic", Snapshot { mic_user: Some("Discord".into()), ..base.clone() }, 1.0), ("four_low", low, 1.0), ("gen2", mk(Art::Gen2, "A very long name for some AirPods", Status::Reconnecting), 1.0), ("max", max, 1.0), ("beats", mk(Art::Buds, "Beats Fit Pro", Status::Connected), 1.0),
            ("closed", Snapshot { in_case: true, ..mk(Art::Four, "AirPods 4", Status::Disconnected) }, 0.0), ("none", Snapshot { art: Art::Buds, ..Default::default() }, 0.0)] {
            let f = Surface::new((CARD_WIN.0 * k) as i32, (CARD_WIN.1 * k) as i32)?; let hot = RefCell::new(vec![]);
            g.draw(&f, k, None, |g| draw_card(g, &s, &t, None, pos, &mut hot.borrow_mut())); save(&format!("card_{n}_{tn}"), &f, Some(bg));
        }
        for (n, s) in [("new", base.clone()), ("done", Snapshot { awake: true, plain: true, restart: true, log: log.clone(), ..base.clone() }), ("blocked", Snapshot { mic_blocked: true, ..base.clone() })] {
            for (i, o) in OPTS.iter().enumerate() { set.knobs[i] = on(&s, *o) as u8 as f32; }
            let h = std::cell::Cell::new(0.0); let hot = RefCell::new(vec![]); let probe = Surface::new(8, 8)?; g.draw(&probe, k, None, |g| h.set(draw_settings(g, &s, &t, &set, &mut hot.borrow_mut())));
            let f = Surface::new((SET_W * k) as i32, (h.get() * k) as i32)?; g.draw(&f, k, Some(t.page), |g| { draw_settings(g, &s, &t, &set, &mut hot.borrow_mut()); }); save(&format!("settings_{n}_{tn}"), &f, None);
        }
    }
    Ok(())
}
