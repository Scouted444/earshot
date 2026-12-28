//! The parts of Earshot with no Windows in them: reading the buds' broadcast, and deciding
//! what to do when the connection changes. Kept separate so they can be tested anywhere.

pub const APPLE: u16 = 0x004C;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind { Buds, Headphones }

/// Bluetooth product id -> name and shape. An id that isn't listed still works.
pub fn model(pid: u16) -> (&'static str, Kind) {
    use Kind::*;
    match pid {
        0x2002 => ("AirPods (1st generation)", Buds),
        0x200F => ("AirPods (2nd generation)", Buds),
        0x2013 => ("AirPods (3rd generation)", Buds),
        0x2019 => ("AirPods 4", Buds),
        0x201B => ("AirPods 4 (ANC)", Buds),
        0x200E => ("AirPods Pro", Buds),
        0x2014 | 0x2024 => ("AirPods Pro 2", Buds),
        0x2027 => ("AirPods Pro 3", Buds),
        0x200A | 0x201F => ("AirPods Max", Headphones),
        0x2006 => ("Beats Solo3", Headphones),
        0x2009 => ("Beats Studio3", Headphones),
        0x200C => ("Beats Solo Pro", Headphones),
        0x2017 => ("Beats Studio Pro", Headphones),
        0x200B => ("Powerbeats Pro", Buds),
        0x2011 => ("Beats Studio Buds", Buds),
        0x2012 => ("Beats Fit Pro", Buds),
        0x2016 => ("Beats Studio Buds +", Buds),
        _ => ("AirPods", Buds),
    }
}

/// Which artwork the card shows. Models without their own picture use Earshot's own drawings.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Art { Gen2, Four, Pro, Max, Buds, Phones }
pub fn art(pid: u16) -> Art {
    match pid {
        0x2002 | 0x200F => Art::Gen2,
        0x2013 | 0x2019 | 0x201B => Art::Four,
        0x200E | 0x2014 | 0x2024 | 0x2027 => Art::Pro,
        0x200A | 0x201F => Art::Max,
        _ => if model(pid).1 == Kind::Headphones { Art::Phones } else { Art::Buds },
    }
}

/// Pulls vendor, product and address out of a Windows Bluetooth device id such as
/// `BTHENUM\{0000110B-...}_VID&0001004C_PID&2014\7&1A2B&0&AABBCCDDEEFF_C00000000`.
pub fn parse_instance_id(id: &str) -> Option<(u16, u16, u64)> {
    let up = id.to_ascii_uppercase();
    let hex = |s: &str| s.chars().take_while(|c| c.is_ascii_hexdigit()).collect::<String>();
    let vid = hex(up.split("VID&").nth(1)?);
    let pid = hex(up.split("PID&").nth(1)?);
    // The first four digits say who assigned the number: 0001 is Bluetooth SIG, 0002 is USB.
    let vendor = u16::from_str_radix(vid.get(vid.len().checked_sub(4)?..)?, 16).ok()?;
    let source = if vid.len() == 8 { &vid[..4] } else { "0001" };
    let apple = (source == "0001" && vendor == APPLE) || (source == "0002" && vendor == 0x05AC);
    let product = u16::from_str_radix(&pid, 16).ok()?;
    let addr = up.rsplit('&').next()?.split('_').next()?;
    if addr.len() != 12 { return None; }
    let addr = u64::from_str_radix(addr, 16).ok()?;
    if addr == 0 { return None; }
    Some((if apple { APPLE } else { vendor }, product, addr))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Cell { pub pct: u8, pub charging: bool }

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Battery { pub left: Option<Cell>, pub right: Option<Cell>, pub case: Option<Cell> }
impl Battery {
    pub fn any(&self) -> bool { self.left.is_some() || self.right.is_some() || self.case.is_some() }
    /// Lowest earpiece, which is the number that matters while listening.
    pub fn lowest(&self) -> Option<u8> {
        match (self.left, self.right) { (Some(a), Some(b)) => Some(a.pct.min(b.pct)), (a, b) => a.or(b).map(|c| c.pct) }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Advert {
    pub pid: u16,
    pub battery: Battery,
    pub both_in_case: bool,
    /// Something is playing or ringing through them, on whichever device holds them.
    pub busy: bool,
}

/// Reads one status broadcast (the bytes after the 0x004C company id).
pub fn parse_advert(d: &[u8]) -> Option<Advert> {
    if d.len() < 11 || d[0] != 0x07 || (d[1] as usize) < 9 || d[2] != 0x01 { return None; }
    let pid = u16::from_le_bytes([d[3], d[4]]);
    let status = d[5];
    let left_is_primary = status & 0x20 != 0;
    let (hi, lo) = (d[6] >> 4, d[6] & 15);
    let flags = d[7] >> 4;
    let cell = |n: u8, charging: bool| (n <= 10).then_some(Cell { pct: n * 10, charging });
    let (l, r, cl, cr) = if left_is_primary { (lo, hi, flags & 1, flags & 2) } else { (hi, lo, flags & 2, flags & 1) };
    Some(Advert {
        pid,
        battery: Battery { left: cell(l, cl != 0), right: cell(r, cr != 0), case: cell(d[7] & 15, flags & 4 != 0) },
        both_in_case: status & 0x04 != 0,
        busy: matches!(d[10], 0x05 | 0x06 | 0x07 | 0x09),
    })
}

/// Other people's AirPods broadcast too. This keeps to the right model, prefers the strongest
/// signal, and sticks with one sender until it goes quiet (senders change address every 15 min).
#[derive(Default)]
pub struct Tracker { sender: u64, rssi: i16, at: u64 }
impl Tracker {
    pub fn accept(&mut self, now: u64, sender: u64, rssi: i16, pid: u16, want: Option<u16>) -> bool {
        if rssi < -86 || want.is_some_and(|w| w != pid) { return false; }
        let quiet = now.saturating_sub(self.at) > 20_000;
        if sender == self.sender || self.at == 0 || quiet || rssi > self.rssi + 8 {
            // Smooth the signal so one lucky packet from a neighbour can't take over.
            self.rssi = if sender == self.sender { (self.rssi * 3 + rssi) / 4 } else { rssi };
            self.sender = sender; self.at = now;
            return true;
        }
        false
    }
}

// ---------------------------------------------------------------- connection watchdog

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cause { LinkLost, Froze, NoSound, NoMic }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Out {
    /// Ask Windows to connect the audio link.
    Reconnect,
    /// Drop the audio link, then connect it again.
    Reset,
    /// Sound works but Windows never brought up the microphone: ask for that part alone.
    ConnectMic,
    Connected,
    Dropped(Cause),
    /// Sound is back after this many milliseconds.
    Recovered(Cause, u64),
    /// Left on purpose: back in the case, or another device is using them.
    PutAway, TakenOver,
    StoppedTrying(Cause),
}

#[derive(Clone, Copy, Debug)]
pub struct Seen { pub age: u64, pub both_in_case: bool, pub busy: bool }

#[derive(Clone, Copy, Debug, Default)]
pub struct Input {
    pub now: u64,
    /// The sound output is live.
    pub audio: bool,
    /// The Bluetooth link is up, whether or not sound works.
    pub link: bool,
    pub frozen: bool,
    pub seen: Option<Seen>,
    pub reconnect: bool,
    pub unfreeze: bool,
    /// An app is recording from the buds right now.
    pub mic_busy: bool,
    /// The microphone is wanted, Windows knows about it, and it isn't live.
    pub mic_missing: bool,
    /// Nothing has played for a few seconds, so a reset won't interrupt anything.
    pub quiet: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Idle,
    Up { since: u64 },
    Down { since: u64, tries: u32, next: u64, cause: Cause },
    /// Out of range for a while. Waits to hear the buds again before trying.
    Away { since: u64, next: u64, cause: Cause },
}

const WAITS: [u64; 6] = [8_000, 10_000, 12_000, 15_000, 30_000, 45_000];
/// AirPods often come back by themselves, and Windows needs a few seconds to bring the sound up
/// once they do. Interrupting that starts it all over again, so leave a fresh link alone this long.
const SETTLE: u64 = 12_000;
const AWAY_FOR: u64 = 30 * 60_000;

pub struct Watchdog {
    pub phase: Phase,
    /// The person chose to disconnect, so leave them alone until they connect again.
    pub hands_off: bool,
    gone_at: Option<u64>,
    silent_at: Option<u64>,
    silent_tries: u32,
    resets: Vec<u64>,
    recovered_at: u64,
    quick: u32,
    mic_since: Option<u64>,
    mic_until: u64,
    /// The music clock kept running during this call, so if it stops now that is a real freeze.
    call_clock: bool,
    nomic_at: Option<u64>,
    nomic_tries: u32,
    link_at: Option<u64>,
}
impl Default for Watchdog { fn default() -> Self { Self::new() } }

impl Watchdog {
    pub fn new() -> Self {
        Self { phase: Phase::Idle, hands_off: false, gone_at: None, silent_at: None, silent_tries: 0, resets: vec![], recovered_at: 0, quick: 0, mic_since: None, mic_until: 0, call_clock: false, nomic_at: None, nomic_tries: 0, link_at: None }
    }
    pub fn user_connect(&mut self) { self.hands_off = false; self.quick = 0; self.silent_tries = 0; self.silent_at = None; self.nomic_tries = 0; self.nomic_at = None; }
    pub fn user_disconnect(&mut self) { self.hands_off = true; self.phase = Phase::Idle; self.gone_at = None; }
    /// After sleep the clocks jump; start measuring again rather than blaming the gap.
    pub fn woke(&mut self) { self.gone_at = None; self.silent_at = None; self.nomic_at = None; }
    /// A frozen clock only counts if it isn't just Windows parking the music link for a call.
    fn frozen(&mut self, i: &Input) -> bool {
        if i.mic_busy {
            let t = *self.mic_since.get_or_insert(i.now); self.mic_until = i.now;
            if !i.frozen && i.now - t > 6_000 { self.call_clock = true; }
            return i.frozen && self.call_clock;
        }
        self.mic_since = None; self.call_clock = false;
        i.frozen && (self.mic_until == 0 || i.now - self.mic_until > 8_000)
    }
    pub fn recovering(&self) -> bool { matches!(self.phase, Phase::Down { .. }) }
    pub fn needs_scan(&self) -> bool { matches!(self.phase, Phase::Down { .. } | Phase::Away { .. }) || self.gone_at.is_some() }

    pub fn tick(&mut self, i: Input) -> Vec<Out> {
        let mut out = vec![];
        let frozen = self.frozen(&i);
        if i.link { self.link_at.get_or_insert(i.now); } else { self.link_at = None; }
        let fresh = i.seen.filter(|s| s.age < 5_000);
        match self.phase {
            Phase::Idle => {
                if i.audio {
                    if !self.hands_off { self.phase = Phase::Up { since: i.now }; self.silent_at = None; self.silent_tries = 0; self.nomic_tries = 0; self.nomic_at = None; out.push(Out::Connected); }
                } else if i.link && !self.hands_off {
                    // Connected according to Windows, but there is no sound output.
                    let t = *self.silent_at.get_or_insert(i.now);
                    if i.now.saturating_sub(t) > SETTLE && i.unfreeze && self.silent_tries < 3 {
                        if self.silent_tries == 0 { out.push(Out::Dropped(Cause::NoSound)); }
                        self.silent_tries += 1; self.silent_at = Some(i.now + 12_000);
                        out.push(Out::Reset);
                    }
                } else { self.silent_at = None; self.silent_tries = 0; }
                // hands_off ends once they have really gone and come back
                if self.hands_off && !i.audio { self.gone_at = Some(i.now); }
                if self.hands_off && i.audio && self.gone_at.is_some() { self.hands_off = false; self.gone_at = None; self.phase = Phase::Up { since: i.now }; out.push(Out::Connected); }
            }
            Phase::Up { since } => {
                if i.audio {
                    self.gone_at = None;
                    if frozen && i.unfreeze {
                        self.resets.retain(|t| i.now - t < 300_000);
                        if self.resets.len() < 3 {
                            self.resets.push(i.now);
                            self.phase = Phase::Down { since: i.now, tries: 1, next: i.now + SETTLE, cause: Cause::Froze };
                            out.push(Out::Dropped(Cause::Froze)); out.push(Out::Reset);
                        }
                        return out;
                    }
                    // Some pairs come up with sound but no microphone. First ask for the microphone
                    // alone; if that doesn't do it, start the whole link again while nothing is playing.
                    if !i.mic_missing || !i.unfreeze { self.nomic_at = None; if !i.mic_missing { self.nomic_tries = 0; } return out; }
                    let t = *self.nomic_at.get_or_insert(i.now);
                    if i.now - since < 6_000 || i.now - t < 6_000 { return out; }
                    match self.nomic_tries {
                        0 | 1 => { self.nomic_tries += 1; self.nomic_at = Some(i.now); out.push(Out::ConnectMic); }
                        2 if i.quiet => { self.nomic_tries += 1; self.nomic_at = None; self.phase = Phase::Down { since: i.now, tries: 1, next: i.now + SETTLE, cause: Cause::NoMic }; out.push(Out::Dropped(Cause::NoMic)); out.push(Out::Reset); }
                        _ => {}
                    }
                } else {
                    // Give Windows a moment: switching profiles blinks the output off and on.
                    let t = *self.gone_at.get_or_insert(i.now);
                    if i.now - t >= 1_500 {
                        self.gone_at = None;
                        if fresh.is_some_and(|s| s.both_in_case) { self.phase = Phase::Idle; out.push(Out::PutAway); return out; }
                        self.quick = if self.recovered_at != 0 && t.saturating_sub(self.recovered_at) < 15_000 { self.quick + 1 } else { 0 };
                        // Coming back only to vanish at once, twice: someone is disconnecting them.
                        if self.quick >= 2 { self.quick = 0; self.phase = Phase::Idle; self.hands_off = true; out.push(Out::StoppedTrying(Cause::LinkLost)); return out; }
                        self.phase = Phase::Down { since: t, tries: 0, next: t + 4_000, cause: Cause::LinkLost };
                    }
                }
            }
            Phase::Down { since, tries, next, cause } => {
                if i.audio && !(matches!(cause, Cause::Froze | Cause::NoMic) && i.now - since < 2_500) {
                    self.recovered_at = i.now; self.phase = Phase::Up { since: i.now };
                    if tries == 0 { out.push(Out::Dropped(cause)); }
                    out.push(Out::Recovered(cause, i.now - since));
                    return out;
                }
                if i.audio { return out; }
                if fresh.is_some_and(|s| s.both_in_case) { self.phase = Phase::Idle; out.push(Out::PutAway); return out; }
                // A broadcast from before the drop would describe this PC's own music, so wait for a newer one.
                if !i.link && fresh.is_some_and(|s| s.busy && s.age + 2_500 < i.now - since) { self.phase = Phase::Idle; out.push(Out::TakenOver); return out; }
                let here = fresh.is_some() && i.now - since > 3_200;
                if i.now >= next || (tries == 0 && here) {
                    if tries == 0 { out.push(Out::Dropped(cause)); }
                    if !i.reconnect { self.phase = Phase::Idle; return out; }
                    // Already coming back: let it finish.
                    if let Some(t) = self.link_at { if i.now - t < SETTLE { self.phase = Phase::Down { since, tries: tries.max(1), next: t + SETTLE, cause }; return out; } }
                    if tries as usize >= WAITS.len() { self.phase = Phase::Away { since, next: i.now + 15_000, cause }; return out; }
                    out.push(if i.link { self.link_at = None; Out::Reset } else { Out::Reconnect });
                    self.phase = Phase::Down { since, tries: tries + 1, next: i.now + WAITS[tries as usize], cause };
                }
            }
            Phase::Away { since, next, cause } => {
                if i.audio { self.recovered_at = i.now; self.phase = Phase::Up { since: i.now }; out.push(Out::Recovered(cause, i.now - since)); return out; }
                if fresh.is_some_and(|s| s.both_in_case) { self.phase = Phase::Idle; out.push(Out::PutAway); return out; }
                if !i.reconnect || i.now - since > AWAY_FOR { self.phase = Phase::Idle; out.push(Out::StoppedTrying(cause)); return out; }
                if i.now >= next && fresh.is_some_and(|s| !s.busy) { out.push(Out::Reconnect); self.phase = Phase::Away { since, next: i.now + 15_000, cause }; }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test] fn reads_ids() {
        assert_eq!(parse_instance_id(r"BTHENUM\{0000110B-0000-1000-8000-00805F9B34FB}_VID&0001004C_PID&2014\7&1A2B3C4D&0&AABBCCDDEEFF_C00000000"), Some((APPLE, 0x2014, 0xAABBCCDDEEFF)));
        assert_eq!(parse_instance_id(r"bthenum\{0000110b-0000-1000-8000-00805f9b34fb}_vid&000205ac_pid&200e\7&1a&0&001122334455_c00000000").unwrap().0, APPLE);
        // USB vendor 0x004C is not Apple
        assert_ne!(parse_instance_id(r"BTHENUM\{0000110B}_VID&0002054C_PID&0CD3\7&1A&0&001122334455_C00000000").unwrap().0, APPLE);
        assert_eq!(parse_instance_id(r"BTHENUM\DEV_AABBCCDDEEFF\7&1A&0&BLUETOOTHDEVICE_AABBCCDDEEFF"), None);
        assert_eq!(parse_instance_id(""), None);
        assert_eq!(parse_instance_id("VID&_PID&"), None);
        assert_eq!(parse_instance_id("VID&12_PID&1\\&é"), None);
    }

    fn ad(status: u8, pods: u8, case: u8, conn: u8) -> Vec<u8> {
        let mut v = vec![0x07, 0x19, 0x01, 0x14, 0x20, status, pods, case, 0x31, 0x00, conn];
        v.extend([0u8; 16]); v
    }
    #[test] fn reads_battery() {
        // left bud is broadcasting: low half is left. 0x_9A = right 90, left 100
        let a = parse_advert(&ad(0x2B, 0x9A, 0x48, 4)).unwrap();
        assert_eq!(a.pid, 0x2014);
        assert_eq!((a.battery.left.unwrap().pct, a.battery.right.unwrap().pct), (100, 90));
        assert_eq!(a.battery.case, Some(Cell { pct: 80, charging: true }));
        assert!(!a.battery.left.unwrap().charging && !a.both_in_case && !a.busy);
        // right bud broadcasting: swapped
        let b = parse_advert(&ad(0x0B, 0x9A, 0x18, 5)).unwrap();
        assert_eq!((b.battery.left.unwrap().pct, b.battery.right.unwrap().pct), (90, 100));
        assert!(b.battery.right.unwrap().charging && !b.battery.left.unwrap().charging && b.busy);
        // 0xF means unknown
        assert_eq!(parse_advert(&ad(0x24, 0xFF, 0x0F, 0)).unwrap().battery, Battery::default());
        assert!(parse_advert(&ad(0x24, 0xFF, 0x0F, 0)).unwrap().both_in_case);
        for n in 0..11 { assert!(parse_advert(&ad(0, 0, 0, 0)[..n]).is_none()); }
    }
    #[test] fn ignores_neighbours() {
        let mut t = Tracker::default();
        assert!(t.accept(1, 10, -50, 0x2014, Some(0x2014)));
        assert!(!t.accept(2, 11, -48, 0x2014, Some(0x2014)));
        assert!(!t.accept(3, 12, -30, 0x200E, Some(0x2014)));
        assert!(t.accept(4, 10, -60, 0x2014, Some(0x2014)));
        assert!(t.accept(30_000, 13, -60, 0x2014, Some(0x2014)));
        assert!(!t.accept(30_001, 13, -95, 0x2014, None));
    }

    /// Runs the watchdog once a second against a scripted world.
    struct World { w: Watchdog, i: Input, log: Vec<(u64, Out)> }
    impl World {
        fn new() -> Self {
            let mut s = Self { w: Watchdog::new(), i: Input { now: 1000, reconnect: true, unfreeze: true, ..Default::default() }, log: vec![] };
            s.i.audio = true; s.i.link = true; s.run(3); assert_eq!(s.log[0].1, Out::Connected); s.log.clear(); s
        }
        fn run(&mut self, secs: u64) { for _ in 0..secs { self.i.now += 1000; for o in self.w.tick(self.i) { self.log.push((self.i.now, o)); } } }
        fn count(&self, o: Out) -> usize { self.log.iter().filter(|x| x.1 == o).count() }
        fn seen(&mut self, case: bool, busy: bool) { self.i.seen = Some(Seen { age: 500, both_in_case: case, busy }); }
        fn down(&mut self) { self.i.audio = false; self.i.link = false; }
        fn up(&mut self) { self.i.audio = true; self.i.link = true; }
    }
    #[test] fn short_blink_is_not_a_drop() { let mut w = World::new(); w.i.audio = false; w.run(1); w.i.audio = true; w.run(5); assert!(w.log.is_empty()); }
    #[test] fn reconnects_after_a_drop() {
        let mut w = World::new(); w.down(); w.seen(false, false); w.run(6);
        assert_eq!(w.count(Out::Reconnect), 1); assert_eq!(w.count(Out::Dropped(Cause::LinkLost)), 1);
        w.up(); w.run(2);
        assert!(w.log.iter().any(|x| matches!(x.1, Out::Recovered(Cause::LinkLost, ms) if ms < 9_000)));
    }
    /// From a real log: the link came back 3 s after the drop, but the sound needed longer.
    #[test] fn leaves_a_returning_link_alone() {
        let mut w = World::new(); w.down(); w.seen(false, false); w.run(3); w.i.link = true; w.run(9);
        assert_eq!(w.count(Out::Reset) + w.count(Out::Reconnect), 0);
        w.up(); w.run(2); assert!(w.log.iter().any(|x| matches!(x.1, Out::Recovered(..))));
    }
    #[test] fn restarts_a_link_that_never_gets_sound() {
        let mut w = World::new(); w.down(); w.seen(false, false); w.run(3); w.i.link = true; w.run(16); assert_eq!(w.count(Out::Reset), 1);
        w.run(8); assert_eq!(w.count(Out::Reset), 1);
    }
    #[test] fn case_is_not_a_drop() {
        let mut w = World::new(); w.down(); w.run(2); w.seen(true, false); w.run(120);
        assert_eq!(w.log.iter().map(|x| x.1).collect::<Vec<_>>(), vec![Out::PutAway]);
    }
    #[test] fn leaves_the_phone_alone() {
        let mut w = World::new(); w.down(); w.seen(false, true); w.run(120);
        assert_eq!(w.count(Out::TakenOver), 1); assert_eq!(w.count(Out::Reconnect), 0);
    }
    #[test] fn our_own_music_is_not_the_phone() {
        let mut w = World::new(); w.down();
        for k in 0..5 { w.i.seen = Some(Seen { age: 100 + k * 1000, both_in_case: false, busy: true }); w.run(1); }
        assert_eq!(w.count(Out::TakenOver), 0); assert_eq!(w.count(Out::Reconnect), 1);
    }
    #[test] fn reconnected_from_windows_counts() { let mut w = World::new(); w.w.user_disconnect(); w.i.audio = false; w.run(5); w.i.audio = true; w.run(2); assert_eq!(w.count(Out::Connected), 1); assert!(!w.w.hands_off); }
    #[test] fn out_of_range_backs_off_then_returns() {
        let mut w = World::new(); w.down(); w.run(240);
        assert_eq!(w.count(Out::Reconnect), 6); assert!(matches!(w.w.phase, Phase::Away { .. }));
        w.run(300); assert_eq!(w.count(Out::Reconnect), 6);
        w.seen(false, false); w.run(3); assert_eq!(w.count(Out::Reconnect), 7);
        w.up(); w.run(2); assert!(matches!(w.w.phase, Phase::Up { .. }));
    }
    #[test] fn gives_up_eventually() { let mut w = World::new(); w.down(); w.run(2400); assert_eq!(w.count(Out::StoppedTrying(Cause::LinkLost)), 1); assert_eq!(w.w.phase, Phase::Idle); }
    #[test] fn respects_disconnect_button() { let mut w = World::new(); w.w.user_disconnect(); w.i.audio = false; w.run(120); w.down(); w.run(60); assert!(w.log.is_empty()); w.up(); w.run(2); assert_eq!(w.count(Out::Connected), 1); }
    #[test] fn respects_disconnect_in_windows() {
        let mut w = World::new(); w.seen(false, false);
        for _ in 0..2 { w.down(); w.run(6); w.up(); w.run(3); }
        w.down(); let n = w.count(Out::Reconnect); w.run(200);
        assert_eq!(w.count(Out::StoppedTrying(Cause::LinkLost)), 1); assert_eq!(w.count(Out::Reconnect), n);
    }
    #[test] fn thaws_a_freeze_but_not_forever() {
        let mut w = World::new(); w.i.frozen = true; w.run(1); assert_eq!(w.count(Out::Reset), 1);
        w.i.frozen = false; w.i.audio = false; w.run(3); w.i.audio = true; w.run(3);
        assert!(w.log.iter().any(|x| matches!(x.1, Out::Recovered(Cause::Froze, _))));
        w.i.frozen = true; w.run(120); assert_eq!(w.count(Out::Reset), 3);
    }
    #[test] fn connected_without_sound() {
        let mut w = World::new(); w.w = Watchdog::new(); w.i.audio = false; w.i.link = true; w.run(200);
        assert_eq!(w.count(Out::Reset), 3); assert_eq!(w.count(Out::Dropped(Cause::NoSound)), 1);
    }
    #[test] fn call_is_not_a_freeze() {
        // Windows 10 stops the music clock while the microphone is open.
        let mut w = World::new(); w.i.mic_busy = true; w.i.frozen = true; w.run(120); w.i.mic_busy = false; w.run(5); w.i.frozen = false; w.run(30);
        assert!(w.log.is_empty());
    }
    #[test] fn real_freeze_during_a_call() { let mut w = World::new(); w.i.mic_busy = true; w.run(20); w.i.frozen = true; w.run(2); assert_eq!(w.count(Out::Reset), 1); }
    #[test] fn freeze_after_a_call() { let mut w = World::new(); w.i.mic_busy = true; w.i.frozen = true; w.run(20); w.i.mic_busy = false; w.run(12); assert_eq!(w.count(Out::Reset), 1); }
    #[test] fn brings_back_the_mic() {
        let mut w = World::new(); w.i.mic_missing = true; w.run(60);
        assert_eq!((w.count(Out::ConnectMic), w.count(Out::Reset)), (2, 0)); // music is playing, so no reset yet
        w.i.quiet = true; w.run(2); assert_eq!(w.count(Out::Reset), 1);
        w.i.audio = false; w.run(3); w.i.audio = true; w.run(200); assert_eq!(w.count(Out::Reset), 1); // tried once, then leaves it
        w.i.mic_missing = false; w.run(2); w.i.mic_missing = true; w.run(15); assert_eq!(w.count(Out::ConnectMic), 4);
    }
    #[test] fn mic_that_shows_up_is_left_alone() { let mut w = World::new(); w.i.mic_missing = true; w.run(4); w.i.mic_missing = false; w.run(60); assert!(w.log.is_empty()); }
    #[test] fn switched_off_means_off() { let mut w = World::new(); w.i.reconnect = false; w.i.unfreeze = false; w.i.frozen = true; w.run(5); w.down(); w.run(300); assert_eq!(w.count(Out::Reconnect) + w.count(Out::Reset), 0); assert_eq!(w.count(Out::Dropped(Cause::LinkLost)), 1); }
}
