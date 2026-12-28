//! Sound endpoints: finding the ones that belong to the buds, connecting them, choosing the
//! default, and holding the stream open so Windows doesn't park it.
use crate::util::*;
use std::sync::{atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}, Mutex};
use windows::core::{interface, Interface, IUnknown, Result, GUID, HRESULT, PCWSTR};
use windows::Win32::{
    Devices::FunctionDiscovery::PKEY_Device_ContainerId,
    Foundation::{CloseHandle, E_FAIL, WAIT_OBJECT_0},
    Media::{Audio::{Endpoints::IAudioMeterInformation, *}, KernelStreaming::*},
    System::{Com::{StructuredStorage::PropVariantClear, *}, Threading::{CreateEventW, WaitForSingleObject}, Variant::VT_CLSID},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Via { Music, Calls }
#[derive(Clone, Debug)]
pub struct Endpoint { pub id: String, pub state: DEVICE_STATE, pub output: bool, pub via: Via, pub filter: Option<String> }
impl Endpoint { pub fn active(&self) -> bool { self.state == DEVICE_STATE_ACTIVE } }

pub fn enumerator() -> Result<IMMDeviceEnumerator> { unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } }

unsafe fn container(d: &IMMDevice) -> Option<GUID> {
    let mut v = d.OpenPropertyStore(STGM_READ).ok()?.GetValue(&PKEY_Device_ContainerId).ok()?;
    let inner = &v.Anonymous.Anonymous;
    let g = (inner.vt == VT_CLSID && !inner.Anonymous.puuid.is_null()).then(|| *inner.Anonymous.puuid);
    let _ = PropVariantClear(&mut v);
    g
}

/// The id of the kernel filter behind an endpoint. Its text also says which Bluetooth profile it is.
unsafe fn filter_id(d: &IMMDevice) -> Result<String> {
    let topo: IDeviceTopology = d.Activate(CLSCTX_ALL, None)?;
    let part: IPart = topo.GetConnector(0)?.GetConnectedTo()?.cast()?;
    Ok(take_pwstr(part.GetTopologyObject()?.GetDeviceId()?))
}

/// Every sound endpoint that belongs to the device with this container id or address.
pub fn endpoints(e: &IMMDeviceEnumerator, want: GUID, addr: u64) -> Vec<Endpoint> {
    let mut out = vec![];
    let hex = format!("{addr:012x}");
    unsafe {
        for flow in [eRender, eCapture] {
            let Ok(list) = e.EnumAudioEndpoints(flow, DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_UNPLUGGED.0 | DEVICE_STATE_DISABLED.0)) else { continue };
            for i in 0..list.GetCount().unwrap_or(0) {
                let Ok(d) = list.Item(i) else { continue };
                let c = container(&d);
                let mine = c.is_some_and(|c| c == want && want != GUID::zeroed());
                // Most endpoints on the PC aren't ours; only open the ones that could be.
                if !mine && c.is_some_and(|c| c != GUID::zeroed()) && want != GUID::zeroed() { continue; }
                let filter = filter_id(&d).ok();
                let low = filter.as_deref().unwrap_or("").to_ascii_lowercase();
                if !mine && !low.contains(&hex) { continue; }
                let calls = low.contains("bthhfenum") || low.contains("0000111e") || low.contains("00001108");
                let (Ok(id), Ok(state)) = (d.GetId(), d.GetState()) else { continue };
                out.push(Endpoint { id: take_pwstr(id), state, output: flow == eRender, via: if calls || flow == eCapture { Via::Calls } else { Via::Music }, filter });
            }
        }
    }
    out
}

/// Asks the Bluetooth audio driver to connect or drop its link. Windows' own Connect button in
/// the Sound control panel sends this same request. No administrator rights needed.
pub fn link(e: &IMMDeviceEnumerator, eps: &[Endpoint], connect: bool, music: bool, calls: bool) -> Result<()> {
    let mut done: Vec<&str> = vec![];
    let mut last: Result<()> = Err(windows::core::Error::new(E_FAIL, "no Bluetooth audio endpoint"));
    let mut order: Vec<&Endpoint> = eps.iter().collect();
    order.sort_by_key(|x| x.via == Via::Calls);
    for ep in order {
        let Some(f) = ep.filter.as_deref() else { continue };
        if done.contains(&f) || (ep.via == Via::Calls && !calls) || (ep.via == Via::Music && !music) { continue; }
        done.push(f);
        let r = (|| unsafe {
            let w = wide(f);
            let ks: IKsControl = e.GetDevice(PCWSTR(w.as_ptr()))?.Activate(CLSCTX_ALL, None)?;
            let mut p = KSIDENTIFIER::default();
            p.Anonymous.Anonymous = KSIDENTIFIER_0_0 {
                Set: KSPROPSETID_BtAudio,
                Id: if connect { KSPROPERTY_ONESHOT_RECONNECT.0 } else { KSPROPERTY_ONESHOT_DISCONNECT.0 } as u32,
                Flags: KSPROPERTY_TYPE_GET,
            };
            let mut got = 0u32;
            ks.KsProperty(&p, size_of::<KSIDENTIFIER>() as u32, std::ptr::null_mut(), 0, &mut got)
        })();
        if r.is_ok() || last.is_err() { last = r; }
    }
    last
}

// Windows has no public call for picking the default output. This is the interface its own
// Sound panel uses; it has kept the same shape since Windows 7.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn _mix(&self) -> HRESULT;
    fn _fmt(&self) -> HRESULT;
    fn _reset(&self) -> HRESULT;
    fn _set_fmt(&self) -> HRESULT;
    fn _period(&self) -> HRESULT;
    fn _set_period(&self) -> HRESULT;
    fn _share(&self) -> HRESULT;
    fn _set_share(&self) -> HRESULT;
    fn _prop(&self) -> HRESULT;
    fn _set_prop(&self) -> HRESULT;
    fn SetDefaultEndpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
    fn SetEndpointVisibility(&self, id: PCWSTR, visible: i32) -> HRESULT;
}
const POLICY: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
fn policy() -> Result<IPolicyConfig> { unsafe { CoCreateInstance(&POLICY, None, CLSCTX_ALL) } }

pub fn default_output(e: &IMMDeviceEnumerator) -> Option<String> { unsafe { Some(take_pwstr(e.GetDefaultAudioEndpoint(eRender, eConsole).ok()?.GetId().ok()?)) } }
pub fn set_default(id: &str) -> Result<()> {
    let (p, w) = (policy()?, wide(id));
    unsafe { p.SetDefaultEndpoint(PCWSTR(w.as_ptr()), eConsole).ok()?; p.SetDefaultEndpoint(PCWSTR(w.as_ptr()), eMultimedia).ok()?; p.SetDefaultEndpoint(PCWSTR(w.as_ptr()), eCommunications).ok() }
}

/// Turns the buds' microphone on or off in Windows. With no mic to open, apps can't push the
/// buds into phone-call mode. The setting is the same one as "Disable" in the Sound panel.
pub fn set_mic(eps: &[Endpoint], on: bool) -> Result<()> {
    let p = policy()?;
    let has_music = eps.iter().any(|x| x.output && x.via == Via::Music);
    for ep in eps.iter().filter(|x| x.via == Via::Calls && (!x.output || has_music)) {
        if (ep.state == DEVICE_STATE_DISABLED) == on {
            let w = wide(&ep.id);
            unsafe { p.SetEndpointVisibility(PCWSTR(w.as_ptr()), on as i32).ok()?; }
        }
    }
    Ok(())
}
/// Makes the buds' microphone the one calls use. The everyday default is left alone, so apps
/// that merely listen in don't pull the buds into call mode.
pub fn set_default_mic(id: &str, everyday: bool) -> Result<()> {
    let (p, w) = (policy()?, wide(id));
    unsafe { if everyday { p.SetDefaultEndpoint(PCWSTR(w.as_ptr()), eConsole).ok()?; } p.SetDefaultEndpoint(PCWSTR(w.as_ptr()), eCommunications).ok() }
}
/// Which default roles this microphone holds: (everyday, calls).
pub fn mic_roles(e: &IMMDeviceEnumerator, id: &str) -> (bool, bool) {
    let has = |r| unsafe { e.GetDefaultAudioEndpoint(eCapture, r).and_then(|d| d.GetId()).map(|s| take_pwstr(s) == id).unwrap_or(false) };
    (has(eConsole), has(eCommunications))
}
/// The name of an app recording from this microphone right now, if any.
pub fn mic_user(e: &IMMDeviceEnumerator, id: &str) -> Option<String> {
    unsafe {
        let w = wide(id);
        let m: IAudioSessionManager2 = e.GetDevice(PCWSTR(w.as_ptr())).ok()?.Activate(CLSCTX_ALL, None).ok()?;
        let list = m.GetSessionEnumerator().ok()?;
        for i in 0..list.GetCount().unwrap_or(0) {
            let Ok(s) = list.GetSession(i) else { continue };
            if s.GetState() != Ok(AudioSessionStateActive) { continue; }
            let pid = s.cast::<IAudioSessionControl2>().and_then(|c| c.GetProcessId()).unwrap_or(0);
            return Some(app_name(pid).unwrap_or_else(|| "an app".into()));
        }
        None
    }
}
/// None when the buds have no microphone endpoint that Windows knows about.
pub fn mic_on(eps: &[Endpoint]) -> Option<bool> {
    let mut m = eps.iter().filter(|x| !x.output).peekable();
    m.peek()?;
    Some(m.any(|x| x.state != DEVICE_STATE_DISABLED))
}
pub fn live_mic(eps: &[Endpoint]) -> Option<&Endpoint> { eps.iter().find(|x| !x.output && x.active()) }

// ---------------------------------------------------------------- keeping the stream open

const LET_GO_AFTER: u64 = 5 * 60_000; // an open stream also keeps the PC awake, so don't hold it forever
const FROZEN_AFTER: u64 = 3_000;

#[derive(Default)]
pub struct Hold { pub target: Mutex<Option<String>>, pub enabled: AtomicBool, pub frozen: AtomicBool, pub holding: AtomicBool, pub last_sound: AtomicU64 }

pub fn hold_thread(h: &'static Hold) {
    unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
    loop {
        let t = h.target.lock().unwrap().clone();
        match t {
            Some(id) => {
                let r = hold(h, &id);
                #[cfg(feature = "demo")]
                if let Err(e) = &r { eprintln!("hold: {e:?}"); }
                drop(r); h.holding.store(false, Relaxed); sleep(700); }
            None => { h.frozen.store(false, Relaxed); sleep(300); }
        }
    }
}

fn hold(h: &Hold, id: &str) -> Result<()> {
    unsafe {
        let w = wide(id);
        let dev = enumerator()?.GetDevice(PCWSTR(w.as_ptr()))?;
        // Without a level meter it can't tell quiet from playing, so it lets go after the time limit.
        let meter: Option<IAudioMeterInformation> = dev.Activate(CLSCTX_ALL, None).ok();
        h.last_sound.store(now(), Relaxed);
        let still = || h.target.lock().unwrap().as_deref() == Some(id);
        // Our own noise peaks at 0.00002, far under this.
        let hear = || if meter.as_ref().is_some_and(|m| m.GetPeakValue().unwrap_or(0.0) > 0.0002) { h.last_sound.store(now(), Relaxed) };
        while still() {
            hear();
            if !h.enabled.load(Relaxed) || now().saturating_sub(h.last_sound.load(Relaxed)) > LET_GO_AFTER {
                h.frozen.store(false, Relaxed); sleep(250); continue;
            }
            let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
            let fmt = CoMem(client.GetMixFormat()?);
            let f = *fmt.0;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, 2_000_000, 0, fmt.0, None)?;
            let ev = CreateEventW(None, false, false, None)?;
            let _guard = Defer(|| { let _ = CloseHandle(ev); });
            client.SetEventHandle(ev)?;
            let size = client.GetBufferSize()?;
            let render: IAudioRenderClient = client.GetService()?;
            let clock: IAudioClock = client.GetService()?;
            let floats = f.wBitsPerSample == 32;
            let mut seed = 0x9E3779B9u32;
            let mut fill = |n: u32| -> Result<()> {
                if n == 0 { return Ok(()); }
                let p = render.GetBuffer(n)?;
                if floats {
                    let s = std::slice::from_raw_parts_mut(p as *mut f32, n as usize * f.nChannels as usize);
                    for x in s { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; *x = (seed as f32 / u32::MAX as f32 - 0.5) * 4e-5; }
                    render.ReleaseBuffer(n, 0)
                } else { render.ReleaseBuffer(n, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) }
            };
            fill(size)?;
            client.Start()?;
            let _stop = Defer(|| { let _ = client.Stop(); });
            h.holding.store(true, Relaxed);
            let (mut pos, mut moved, mut looped) = (0u64, now(), now());
            while still() && h.enabled.load(Relaxed) {
                let woke = WaitForSingleObject(ev, 400) == WAIT_OBJECT_0;
                let t = now();
                if t - looped > 2_000 { moved = t; } // the PC slept; that isn't a freeze
                looped = t;
                if woke { fill(size - client.GetCurrentPadding()?)?; }
                let mut p = 0u64;
                clock.GetPosition(&mut p, None)?;
                if p != pos { pos = p; moved = t; h.frozen.store(false, Relaxed); }
                else if t - moved > FROZEN_AFTER { h.frozen.store(true, Relaxed); }
                hear();
                if t.saturating_sub(h.last_sound.load(Relaxed)) > LET_GO_AFTER { break; }
            }
            h.holding.store(false, Relaxed);
        }
        Ok(())
    }
}

/// Runs the stream holder on the default output for 20 seconds and logs what it reports.
#[cfg(feature = "demo")]
pub fn hold_test(file: &str) {
    let h: &'static Hold = Box::leak(Box::default());
    let id = enumerator().ok().and_then(|e| default_output(&e));
    let mut o = format!("output {id:?}\n");
    *h.target.lock().unwrap() = id; h.enabled.store(true, Relaxed);
    std::thread::spawn(move || hold_thread(h));
    for i in 0..40 { sleep(500); o += &format!("{:4.1}s holding={} frozen={} quiet_for={}ms\n", (i + 1) as f32 * 0.5, h.holding.load(Relaxed), h.frozen.load(Relaxed), now() - h.last_sound.load(Relaxed)); let _ = std::fs::write(file, &o); }
}
