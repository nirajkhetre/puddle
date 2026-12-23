//! Everything we ask Windows for: open windows, installed apps, icons, sound, battery, load, music and the real taskbar.
use crate::{log, tools::Live};
use std::{mem::size_of, sync::mpsc, time::Duration};
use windows::{
    Media::Control::*,
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        Media::Audio::{Endpoints::*, *},
        Storage::{EnhancedStorage::*, Packaging::Appx::*},
        System::{Com::*, Power::*, Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW}, SystemInformation::*, Threading::*},
        UI::{Input::KeyboardAndMouse::*, Shell::{PropertiesSystem::*, *}, WindowsAndMessaging::*},
    },
    core::*,
};

pub fn wide(b: &[u16]) -> String { String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())]) }

pub fn reg_string(path: &str, name: &str) -> Option<String> {
    let mut buf = [0u16; 256];
    let mut len = 512u32;
    let hr = unsafe { SHGetValueW(HKEY_CURRENT_USER, &HSTRING::from(path), &HSTRING::from(name), None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len)) };
    (hr == ERROR_SUCCESS).then(|| wide(&buf))
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub fn autostart() -> bool { reg_string(RUN, "puddle").is_some() }
pub fn set_autostart(on: bool) {
    let (key, name) = (HSTRING::from(RUN), w!("puddle"));
    let done = unsafe {
        if on {
            let exe: Vec<u16> = format!("\"{}\"", std::env::current_exe().unwrap_or_default().display()).encode_utf16().chain([0]).collect();
            RegSetKeyValueW(HKEY_CURRENT_USER, &key, name, REG_SZ.0, Some(exe.as_ptr() as *const _), exe.len() as u32 * 2)
        } else { RegDeleteKeyValueW(HKEY_CURRENT_USER, &key, name) }
    };
    if done != ERROR_SUCCESS { log(&format!("start with Windows: {done:?}")); }
}

// ---- windows and apps -------------------------------------------------------------------------------------------

/// One slot on the bar: a pinned app, a running app, or both. `id` is an exe path (lowercase) or an app user model id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct App { pub id: String, pub name: String, pub open: String, pub pinned: bool, pub wins: Vec<isize> }
#[derive(Clone, Debug)]
pub struct Entry { pub id: String, pub name: String }

unsafe fn prop(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<String> {
    let v = unsafe { store.GetValue(key).ok()? };
    let s = v.to_string();
    (!s.is_empty()).then_some(s)
}

fn window_id(h: HWND) -> Option<String> {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut buf, mut n) = ([0u16; 1024], 1024u32);
        let exe = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).ok().map(|_| String::from_utf16_lossy(&buf[..n as usize]).to_lowercase());
        let (mut fam, mut m) = ([0u16; 512], 512u32);
        let packaged = GetApplicationUserModelId(p, &mut m, Some(PWSTR(fam.as_mut_ptr()))) == ERROR_SUCCESS;
        let _ = CloseHandle(p);
        let exe = exe?;
        if exe.ends_with("applicationframehost.exe") {
            let store: IPropertyStore = SHGetPropertyStoreForWindow(h).ok()?;
            return prop(&store, &PKEY_AppUserModel_ID);
        }
        Some(if packaged { wide(&fam) } else { exe })
    }
}

fn is_app_window(h: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(h).as_bool() { return false; }
        let ex = WINDOW_EX_STYLE(GetWindowLongPtrW(h, GWL_EXSTYLE) as u32);
        let owned = GetWindow(h, GW_OWNER).map(|o| !o.is_invalid()).unwrap_or(false);
        if ex.contains(WS_EX_TOOLWINDOW) || ex.contains(WS_EX_NOACTIVATE) || (owned && !ex.contains(WS_EX_APPWINDOW)) { return false; }
        if GetWindowTextLengthW(h) == 0 || cloaked(h) { return false; }
        !is_desktop(h) && class(h) != "Shell_TrayWnd"
    }
}
pub fn class(h: HWND) -> String {
    let mut c = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut c) } as usize;
    String::from_utf16_lossy(&c[..n])
}
pub fn is_desktop(h: HWND) -> bool { unsafe { IsWindowVisible(h).as_bool() && matches!(class(h).as_str(), "Progman" | "WorkerW") } }
fn cloaked(h: HWND) -> bool {
    let mut c = 0u32;
    unsafe { DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut c as *mut u32 as *mut _, 4).is_ok() && c != 0 }
}
pub fn all_windows() -> Vec<HWND> {
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL { unsafe { (*(l.0 as *mut Vec<HWND>)).push(h) }; true.into() }
    let mut v: Vec<HWND> = vec![];
    unsafe { let _ = EnumWindows(Some(each), LPARAM(&mut v as *mut _ as isize)); }
    v
}
pub fn title(h: isize) -> String {
    let mut b = [0u16; 200];
    let n = unsafe { GetWindowTextW(HWND(h as *mut _), &mut b) } as usize;
    String::from_utf16_lossy(&b[..n])
}

/// Pinned apps first, in their old order, then whatever else is running, oldest first.
pub fn apps(prev: &[App], pins: &[App]) -> Vec<App> {
    let mut out: Vec<App> = pins.to_vec();
    for p in prev { if !p.pinned { out.push(App { wins: vec![], ..p.clone() }); } }
    for h in all_windows().into_iter().filter(|h| is_app_window(*h)) {
        let Some(id) = window_id(h) else { continue };
        let i = match out.iter().position(|a| a.id.eq_ignore_ascii_case(&id)) {
            Some(i) => i,
            None => {
                let name = if id.contains('!') { title(h.0 as isize) } else { stem(&id) };
                let open = if id.contains('!') { format!(r"shell:AppsFolder\{id}") } else { id.clone() };
                out.push(App { id, name, open, pinned: false, wins: vec![] });
                out.len() - 1
            }
        };
        out[i].wins.push(h.0 as isize);
    }
    out.retain(|a| a.pinned || !a.wins.is_empty());
    out
}
fn stem(p: &str) -> String {
    let s = p.rsplit('\\').next().unwrap_or(p).trim_end_matches(".exe").trim_end_matches(".lnk");
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// The apps already pinned to the Windows taskbar.
pub fn pins() -> Vec<App> {
    let dir = std::env::var("APPDATA").unwrap_or_default() + r"\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar";
    let mut v = vec![];
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = f.path();
        if path.extension().is_none_or(|e| e != "lnk") { continue; }
        let path = path.to_string_lossy().to_string();
        let target = unsafe {
            (|| -> Result<String> {
                let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
                l.cast::<IPersistFile>()?.Load(&HSTRING::from(&path), STGM_READ)?;
                let mut b = [0u16; 520];
                let _ = l.GetPath(&mut b, std::ptr::null_mut(), 0);
                let t = wide(&b).to_lowercase();
                if !t.is_empty() { return Ok(t); }
                let id = prop(&l.cast::<IPropertyStore>()?, &PKEY_AppUserModel_ID).unwrap_or_default();
                Ok(if id == "Microsoft.Windows.Explorer" { std::env::var("WINDIR").unwrap_or_default().to_lowercase() + r"\explorer.exe" } else { id })
            })()
        };
        match target {
            Ok(id) if !id.is_empty() => v.push(App { name: stem(&path), id, open: path, pinned: true, wins: vec![] }),
            _ => log(&format!("pin skipped: {path}")),
        }
    }
    v
}

/// Every app in the Start menu.
pub fn installed() -> Vec<Entry> {
    let mut v: Vec<Entry> = vec![];
    let go = || -> Result<Vec<Entry>> {
        unsafe {
            let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
            let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
            let mut out = vec![];
            loop {
                let mut one = [None];
                if items.Next(&mut one, None).is_err() { break; }
                let Some(it) = one[0].take() else { break };
                let s = |k| it.GetDisplayName(k).map(|p: PWSTR| { let s = p.to_string().unwrap_or_default(); CoTaskMemFree(Some(p.0 as *const _)); s });
                if let (Ok(name), Ok(id)) = (s(SIGDN_NORMALDISPLAY), s(SIGDN_PARENTRELATIVEPARSING)) { out.push(Entry { id, name }); }
            }
            Ok(out)
        }
    };
    match go() { Ok(x) => v = x, Err(e) => log(&format!("installed apps: {e}")) }
    v.retain(|e| { let n = e.name.to_lowercase(); !n.contains("uninstall") && !e.id.starts_with("http") });
    v.sort_by_key(|e| e.name.to_lowercase());
    v.dedup_by(|a, b| a.name == b.name);
    v
}

/// Icon pixels (premultiplied BGRA) for an exe path, a shortcut or an app id.
pub fn icon(id: &str, size: i32) -> Option<(Vec<u8>, u32, u32)> {
    unsafe {
        let path = if id.contains(r":\") { id.to_string() } else { format!(r"shell:AppsFolder\{id}") };
        let f: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let bmp = f.GetImage(SIZE { cx: size, cy: size }, SIIGBF_ICONONLY).ok()?;
        let mut info = BITMAP::default();
        GetObjectW(bmp.into(), size_of::<BITMAP>() as i32, Some(&mut info as *mut _ as *mut _));
        let (w, h) = (info.bmWidth, info.bmHeight.abs());
        let mut bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        GetDIBits(dc, bmp, 0, h as u32, Some(px.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        let _ = DeleteObject(bmp.into());
        for p in px.chunks_exact_mut(4) { for i in 0..3 { p[i] = p[i].min(p[3]); } }
        Some((px, w as u32, h as u32))
    }
}

pub fn launch(what: &str) {
    let r = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(what), None, None, SW_SHOWNORMAL) };
    if r.0 as isize <= 32 { log(&format!("could not open {what}: {}", r.0 as isize)); }
}
pub fn focus(h: isize) {
    unsafe {
        let h = HWND(h as *mut _);
        if IsIconic(h).as_bool() { let _ = ShowWindowAsync(h, SW_RESTORE); }
        if !SetForegroundWindow(h).as_bool() { SwitchToThisWindow(h, true); }
    }
}
/// Asks the window to close, the way its own X does, so it can still offer to save.
pub fn close(h: isize) { unsafe { let _ = PostMessageW(Some(HWND(h as *mut _)), WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize), LPARAM(0)); } }
pub fn minimised(h: isize) -> bool { unsafe { IsIconic(HWND(h as *mut _)).as_bool() } }
/// Width over height of a window, without its invisible resize border.
pub fn aspect(h: isize) -> f32 {
    let mut r = RECT::default();
    let ok = unsafe { DwmGetWindowAttribute(HWND(h as *mut _), DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, size_of::<RECT>() as u32).is_ok() };
    if !ok || minimised(h) || r.bottom <= r.top { 1.6 } else { (r.right - r.left) as f32 / (r.bottom - r.top) as f32 }
}
/// A live picture of another window. Windows itself keeps it up to date; we never see or copy the pixels.
/// It needs an ordinary window to land on, so it floats just above the liquid and lets the mouse through.
pub struct Peek { hwnd: HWND, thumb: isize }
impl Peek {
    pub fn new(host: HWND, src: isize, w: i32, h: i32) -> Option<Peek> {
        unsafe {
            let thumb = DwmRegisterThumbnail(host, HWND(src as *mut _)).map_err(|e| log(&format!("preview: {e}")));
            let Ok(thumb) = thumb else { let _ = DestroyWindow(host); return None };
            let _ = DwmSetWindowAttribute(host, DWMWA_WINDOW_CORNER_PREFERENCE, &DWMWCP_ROUNDSMALL as *const _ as *const _, 4);
            let _ = DwmUpdateThumbnailProperties(thumb, &DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY, opacity: 255, fVisible: true.into(),
                rcDestination: RECT { left: 0, top: 0, right: w, bottom: h }, ..Default::default()
            });
            let p = Peek { hwnd: host, thumb };
            p.fade(0.);
            let _ = SetWindowPos(host, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            Some(p)
        }
    }
    pub fn fade(&self, a: f32) { unsafe { let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), (a.clamp(0., 1.) * 255.) as u8, LWA_ALPHA); } }
}
impl Drop for Peek { fn drop(&mut self) { unsafe { let _ = DwmUnregisterThumbnail(self.thumb); let _ = DestroyWindow(self.hwnd); } } }

pub fn press(k: VIRTUAL_KEY) {
    unsafe { keybd_event(k.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0); keybd_event(k.0 as u8, 0, KEYEVENTF_KEYUP, 0); }
}

// ---- readings ---------------------------------------------------------------------------------------------------

pub struct Sys { vol: Option<IAudioEndpointVolume>, meter: Option<IAudioMeterInformation>, cpu: (u64, u64) }
impl Sys {
    pub fn new() -> Sys { let mut s = Sys { vol: None, meter: None, cpu: (0, 0) }; s.open_audio(); s }
    fn open_audio(&mut self) {
        let dev = unsafe { CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL).and_then(|e| e.GetDefaultAudioEndpoint(eRender, eMultimedia)) };
        self.vol = dev.as_ref().ok().and_then(|d| unsafe { d.Activate(CLSCTX_ALL, None).ok() });
        self.meter = dev.ok().and_then(|d| unsafe { d.Activate(CLSCTX_ALL, None).ok() });
    }
    pub fn read(&mut self, l: &mut Live) {
        unsafe {
            let t = GetLocalTime();
            l.time = format!("{:02}:{:02}", t.wHour, t.wMinute);
            l.date = format!("{} {} {}", ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"][t.wDayOfWeek as usize % 7], t.wDay,
                ["", "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"][t.wMonth as usize % 13]);
            let mut p = SYSTEM_POWER_STATUS::default();
            if GetSystemPowerStatus(&mut p).is_ok() && p.BatteryLifePercent <= 100 {
                l.on_battery = p.ACLineStatus == 0;
                l.battery = p.BatteryLifePercent as f32 / 100.; l.charging = p.ACLineStatus == 1; }
            let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
            if GlobalMemoryStatusEx(&mut m).is_ok() { l.ram = m.dwMemoryLoad as f32 / 100.; }
            let (mut idle, mut kern, mut user) = Default::default();
            if GetSystemTimes(Some(&mut idle), Some(&mut kern), Some(&mut user)).is_ok() {
                let n = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
                let now = (n(idle), n(kern) + n(user));
                let (di, dt) = (now.0.saturating_sub(self.cpu.0), now.1.saturating_sub(self.cpu.1));
                if dt > 0 && self.cpu.1 > 0 { l.cpu = 1. - di as f32 / dt as f32; }
                self.cpu = now;
            }
        }
        self.read_volume(l);
    }
    pub fn read_volume(&mut self, l: &mut Live) {
        let got = self.vol.as_ref().and_then(|v| unsafe { Some((v.GetMasterVolumeLevelScalar().ok()?, v.GetMute().ok()?.as_bool())) });
        match got { Some((v, m)) => { l.volume = v; l.muted = m; } None => self.open_audio() } // the output device changed
    }
    pub fn set_volume(&self, v: f32) { if let Some(e) = &self.vol { unsafe { let _ = e.SetMasterVolumeLevelScalar(v.clamp(0., 1.), std::ptr::null()); let _ = e.SetMute(false, std::ptr::null()); } } }
    pub fn set_mute(&self, on: bool) { if let Some(e) = &self.vol { unsafe { let _ = e.SetMute(on, std::ptr::null()); } } }
    pub fn peak(&self) -> f32 { self.meter.as_ref().and_then(|m| unsafe { m.GetPeakValue().ok() }).unwrap_or(0.) }
}

pub enum News { Icon(String, Vec<u8>, u32, u32), Apps(Vec<Entry>), Song { title: String, artist: String, playing: bool } }
pub struct Ask(pub String, pub i32);

/// Slow work stays off the drawing thread: one thread fetches icons, another lists the apps and follows the music.
pub fn worker(hwnd: isize, wake: u32) -> (mpsc::Sender<Ask>, mpsc::Receiver<News>) {
    let (ask, asked) = mpsc::channel::<Ask>();
    let (tell, news) = mpsc::channel::<News>();
    let send = move |tell: &mpsc::Sender<News>, n: News| {
        let ok = tell.send(n).is_ok();
        unsafe { let _ = PostMessageW(Some(HWND(hwnd as *mut _)), wake, WPARAM(0), LPARAM(0)); }
        ok
    };
    let icons = tell.clone();
    std::thread::spawn(move || {
        // Single-threaded on purpose: from any other kind of thread, game shortcuts come back as blank pages.
        unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
        for Ask(id, size) in asked { if let Some((px, w, h)) = icon(&id, size) { send(&icons, News::Icon(id, px, w, h)); } }
    });
    std::thread::spawn(move || {
        unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
        send(&tell, News::Apps(installed()));
        let media = match GlobalSystemMediaTransportControlsSessionManager::RequestAsync().and_then(|o| o.join()) { Ok(m) => m, Err(e) => return log(&format!("media: {e}")) };
        let song = || -> Result<(String, String, bool)> {
            let s = media.GetCurrentSession()?;
            let p = s.TryGetMediaPropertiesAsync()?.join()?;
            let on = s.GetPlaybackInfo()?.PlaybackStatus()? == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
            Ok((p.Title()?.to_string(), p.Artist()?.to_string(), on))
        };
        let mut last = Default::default();
        loop {
            // ponytail: asks Windows for the song once a second; its change events would save a little more.
            let now = song().unwrap_or_default();
            if now != last {
                last = now.clone();
                if !send(&tell, News::Song { title: now.0, artist: now.1, playing: now.2 }) { return; }
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    (ask, news)
}

// ---- the real taskbar -------------------------------------------------------------------------------------------

pub fn native_bars() -> Vec<HWND> {
    let mut v = vec![];
    unsafe {
        if let Ok(h) = FindWindowW(w!("Shell_TrayWnd"), None) { v.push(h); }
        let mut at = None;
        while let Ok(h) = FindWindowExW(None, at, w!("Shell_SecondaryTrayWnd"), None) { v.push(h); at = Some(h); }
    }
    v
}
pub fn work_area() -> RECT {
    let mut r = RECT::default();
    unsafe { let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut r as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)); }
    r
}
fn set_work_area(mut r: RECT) { unsafe { let _ = SystemParametersInfoW(SPI_SETWORKAREA, 0, Some(&mut r as *mut _ as *mut _), SPIF_SENDCHANGE); } }

/// Hide the Windows taskbar and give its space to other windows. Safe to call every second: it only acts on what changed.
/// Asking for auto-hide (ABM_SETSTATE) is the documented way, but Windows 11 26H2 ignores it.
pub fn hide_native(area: RECT) {
    for h in native_bars() { unsafe { if IsWindowVisible(h).as_bool() { let _ = ShowWindow(h, SW_HIDE); } } }
    if work_area() != area { set_work_area(area); }
}
pub fn show_native(area: Option<RECT>) {
    for h in native_bars() { unsafe { let _ = ShowWindow(h, SW_SHOWNA); } }
    if let Some(a) = area { set_work_area(a); }
}
/// Second process: waits for us to end for any reason, crash included, then gives back the Windows taskbar and the
/// strip we reserved. Windows does not free that strip by itself when an app dies.
pub fn guard(pid: u32, bar: isize) {
    unsafe {
        if pid != 0 && let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) { WaitForSingleObject(p, INFINITE); }
        if native_bars().iter().any(|h| !IsWindowVisible(*h).as_bool()) { show_native(None); }
        unreserve(HWND(bar as *mut _));
        // Adding and removing a one-pixel bar makes Explorer work out the usable area again from scratch.
        if let Ok(h) = CreateWindowExW(WS_EX_TOOLWINDOW, w!("STATIC"), None, WS_POPUP, 0, 0, 1, 1, None, None, None, None) {
            reserve(h, WM_APP, 1, (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)));
            unreserve(h);
        }
    }
}

/// Reserve a strip at the bottom of the screen, like any taskbar does, so maximised windows stop above it.
pub fn reserve(h: HWND, msg: u32, px: i32, screen: (i32, i32)) {
    unsafe {
        let mut d = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: h, uCallbackMessage: msg, uEdge: ABE_BOTTOM, ..Default::default() };
        SHAppBarMessage(ABM_NEW, &mut d);
        d.rc = RECT { left: 0, top: screen.1 - px, right: screen.0, bottom: screen.1 };
        SHAppBarMessage(ABM_QUERYPOS, &mut d);
        d.rc.top = d.rc.bottom - px;
        SHAppBarMessage(ABM_SETPOS, &mut d);
    }
}
pub fn unreserve(h: HWND) { unsafe { SHAppBarMessage(ABM_REMOVE, &mut APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: h, ..Default::default() }); } }

/// Is there an app window under this point, or is it bare desktop?
pub fn over_window(x: i32, y: i32) -> bool {
    all_windows().into_iter().any(|h| {
        let mut r = RECT::default();
        is_app_window(h) && unsafe { !IsIconic(h).as_bool() && GetWindowRect(h, &mut r).is_ok() } && x >= r.left && x < r.right && y >= r.top && y < r.bottom
    })
}
