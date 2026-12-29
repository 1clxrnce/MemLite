#![windows_subsystem = "windows"]
//! MemLite: a tiny tray memory cleaner.
mod clean;
mod hotkey;
mod panel;
mod startup;
mod update;

use std::{
    io::Write,
    mem::size_of,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering::Relaxed},
        Mutex,
    },
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{LibraryLoader::GetModuleHandleW, Registry::*, SystemInformation::*, Threading::*},
    UI::{Shell::*, WindowsAndMessaging::*},
};

const WM_TRAY: u32 = WM_APP + 1;
const WM_CLEANED: u32 = WM_APP + 2;
const WM_SHOW_PANEL: u32 = WM_APP + 3;
const WM_UPDATE: u32 = WM_APP + 4;
const TICK: usize = 1;
const FOLLOW_UP: usize = 2;
const MIN: u64 = 60_000;
const COOLDOWN: u64 = 5 * MIN;
const MAX_COOLDOWN: u64 = 60 * MIN;
/// An auto clean that gains less than this doubles the wait before the next one.
const WORTHWHILE: i64 = 200 << 20;

/// Everything clickable in the panel. The panel handles moving between its own pages.
#[derive(Clone, Copy)]
pub enum Cmd { Clean, ToggleAuto, Level(u32), Apps, Back, Exclude(usize), Keys, KeysOff, ToggleNotify, ToggleStartup, Update, Exit }

static AUTO_PCT: AtomicU32 = AtomicU32::new(15);
static NOTIFY: AtomicBool = AtomicBool::new(true);
static BUSY: AtomicBool = AtomicBool::new(false);
static WAS_AUTO: AtomicBool = AtomicBool::new(false);
static LOW_TICKS: AtomicU32 = AtomicU32::new(0);
static NEXT_AUTO: AtomicU64 = AtomicU64::new(0);
static LEVEL: AtomicU32 = AtomicU32::new(15); // remembered while auto is off
static WAIT: AtomicU64 = AtomicU64::new(COOLDOWN);
static SHOWN: AtomicU32 = AtomicU32::new(u32::MAX);
static ICON: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static CACHE_CLEARED: AtomicU64 = AtomicU64::new(0);
static LAST: Mutex<String> = Mutex::new(String::new());
static ACTIVE_APP: Mutex<String> = Mutex::new(String::new());
static EXCLUDED: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn size(bytes: u64) -> String {
    let mb = bytes >> 20;
    if mb >= 1000 { format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64) } else { format!("{mb} MB") }
}

fn change(a: &clean::Mem, b: &clean::Mem) -> String {
    format!("available {} -> {}, cache {} -> {}", size(a.avail), size(b.avail), size(a.cache), size(b.cache))
}

/// Appends to MemLite.log next to the exe; starts over at 64 KB.
fn log(line: &str) {
    let Ok(path) = std::env::current_exe().map(|p| p.with_extension("log")) else { return };
    let big = std::fs::metadata(&path).is_ok_and(|m| m.len() > 64 * 1024);
    let file = std::fs::OpenOptions::new().create(true).write(true).append(!big).truncate(big).open(path);
    if let Ok(mut f) = file {
        let t = unsafe {
            let mut t = std::mem::zeroed();
            GetLocalTime(&mut t);
            t
        };
        let _ = writeln!(
            f, "{}-{:02}-{:02} {:02}:{:02}:{:02} {line}",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
        );
    }
}

// ---- settings (HKCU\Software\MemLite) ----

fn load(name: &str) -> Option<String> {
    unsafe {
        let mut buf = [0u16; 2048];
        let mut len = 4096u32;
        let r = RegGetValueW(
            HKEY_CURRENT_USER, w("Software\\MemLite").as_ptr(), w(name).as_ptr(),
            RRF_RT_REG_SZ, null_mut(), buf.as_mut_ptr() as _, &mut len,
        );
        (r == 0).then(|| String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]))
    }
}

pub fn save(name: &str, value: &str) {
    let v = w(value);
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER, w("Software\\MemLite").as_ptr(), w(name).as_ptr(),
            REG_SZ, v.as_ptr() as _, (v.len() * 2) as u32,
        );
    }
}

fn load_settings() {
    if let Some(p) = load("AutoBelowPercent").and_then(|s| s.parse().ok()) {
        AUTO_PCT.store(p, Relaxed);
        if p > 0 {
            LEVEL.store(p, Relaxed);
        }
    }
    hotkey::load(load("Shortcut"));
    NOTIFY.store(load("Notify").as_deref() != Some("0"), Relaxed);
    *EXCLUDED.lock().unwrap() =
        load("Exclude").unwrap_or_default().split('|').filter(|s| !s.is_empty()).map(|s| s.to_lowercase()).collect();
}

// ---- tray ----

/// Draws the used-RAM percentage on a small rounded tile.
unsafe fn make_icon(pct: u32) -> HICON {
    let s = GetSystemMetrics(SM_CXSMICON).max(16);
    let Some(mut c) = panel::Canvas::new(s, s) else { return null_mut() };
    c.pixels().fill(0xFF00_0000 | match pct { 0..=79 => 0x3A3A3A, 80..=89 => 0xB8640A, _ => 0xC42B1C });
    let px = if pct >= 100 { s * 6 / 10 } else { s * 3 / 4 };
    c.text(&pct.to_string(), RECT { left: 0, top: 0, right: s, bottom: s }, px, panel::SEMIBOLD, 0xFFFFFF, DT_CENTER);
    // GDI leaves alpha at 0, so cut the rounded tile out by hand.
    let (f, r) = (s as f32, s as f32 * 0.22);
    for (i, p) in c.pixels().iter_mut().enumerate() {
        let (x, y) = ((i as i32 % s) as f32 + 0.5, (i as i32 / s) as f32 + 0.5);
        let a = (0.5 - panel::rounded(x, y, 0.0, 0.0, f, f, r)).clamp(0.0, 1.0);
        *p = *p & 0xFF_FFFF | ((a * 255.0) as u32) << 24;
    }
    let mask = CreateBitmap(s, s, 1, 1, null());
    let icon = CreateIconIndirect(&ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: c.bmp });
    DeleteObject(mask);
    icon
}

fn copy_text(dst: &mut [u16], s: &str) {
    let n = dst.len() - 1;
    for (d, c) in dst[..n].iter_mut().zip(s.encode_utf16()) {
        *d = c;
    }
}

unsafe fn nid(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut n: NOTIFYICONDATAW = std::mem::zeroed();
    n.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    n.hWnd = hwnd;
    n.uID = 1;
    n
}

unsafe fn update_tray(hwnd: HWND, add: bool) {
    let m = clean::memory();
    // Skip all drawing while the number has not moved.
    if SHOWN.swap(m.used_pct, Relaxed) == m.used_pct && !add {
        return;
    }
    let icon = make_icon(m.used_pct);
    let mut n = nid(hwnd);
    n.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
    n.uCallbackMessage = WM_TRAY;
    n.hIcon = icon;
    copy_text(&mut n.szTip, &format!("MemLite: {}% used, {} available", m.used_pct, size(m.avail)));
    if Shell_NotifyIconW(if add { NIM_ADD } else { NIM_MODIFY }, &n) == 0 {
        SHOWN.store(u32::MAX, Relaxed); // taskbar not ready; try again next tick
        if !add {
            Shell_NotifyIconW(NIM_ADD, &n);
        }
    }
    let old = ICON.swap(icon as isize, Relaxed);
    if old != 0 {
        DestroyIcon(old as HICON);
    }
}

unsafe fn balloon(hwnd: HWND, title: &str, text: &str) {
    let mut n = nid(hwnd);
    n.uFlags = NIF_INFO;
    n.dwInfoFlags = NIIF_NONE | NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME;
    copy_text(&mut n.szInfoTitle, title);
    copy_text(&mut n.szInfo, text);
    Shell_NotifyIconW(NIM_MODIFY, &n);
}

/// Remembers the app in front, which automatic cleaning leaves alone. Shell windows
/// are ignored because clicking the tray makes Explorer the front app.
unsafe fn note_active_app() {
    let mut pid = 0;
    GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
    if pid == 0 || pid == GetCurrentProcessId() {
        return;
    }
    if let Some(name) = clean::process_name(pid) {
        if !["memlite.exe", "explorer.exe", "shellexperiencehost.exe", "startmenuexperiencehost.exe", "searchhost.exe"].contains(&name.as_str()) {
            *ACTIVE_APP.lock().unwrap() = name;
        }
    }
}

fn start_clean(hwnd: HWND, auto: bool) {
    if BUSY.swap(true, Relaxed) {
        return;
    }
    WAS_AUTO.store(auto, Relaxed);
    let excluded = EXCLUDED.lock().unwrap().clone();
    let active = auto.then(|| ACTIVE_APP.lock().unwrap().clone());
    let target = hwnd as isize;
    std::thread::spawn(move || unsafe {
        let (before, after, steps) = clean::run(&excluded, active);
        let kind = if auto { "auto (gentle)" } else { "full clean" };
        log(&format!("{kind}: {} | {steps}", change(&before, &after)));
        CACHE_CLEARED.store(before.cache.saturating_sub(after.cache), Relaxed);
        PostMessageW(target as HWND, WM_CLEANED, before.avail as usize, after.avail as isize);
    });
}

unsafe fn cleaned(hwnd: HWND, before: u64, after: u64) {
    BUSY.store(false, Relaxed);
    let gain = after as i64 - before as i64;
    // Do not keep hammering the disk when there is little left to reclaim.
    let wait = if WAS_AUTO.load(Relaxed) && gain < WORTHWHILE {
        (WAIT.load(Relaxed) * 2).min(MAX_COOLDOWN)
    } else {
        COOLDOWN
    };
    WAIT.store(wait, Relaxed);
    NEXT_AUTO.store(GetTickCount64() + wait, Relaxed);
    let cache = CACHE_CLEARED.load(Relaxed);
    let result = match (gain >> 20 > 0, cache >> 20 > 0) {
        (true, true) => format!("Freed {} and cleared {} of cache", size(gain as u64), size(cache)),
        (true, false) => format!("Freed {}", size(gain as u64)),
        (false, true) => format!("Cleared {} of cache", size(cache)),
        _ => "Nothing left to free".into(),
    };
    *LAST.lock().unwrap() = result.clone();
    update_tray(hwnd, false);
    panel::refresh();
    if NOTIFY.load(Relaxed) && !panel::is_open() && !WAS_AUTO.load(Relaxed) {
        balloon(hwnd, &result, &format!("{} now available", size(after)));
    }
    SetTimer(hwnd, FOLLOW_UP, MIN as u32, None);
}

/// A game, video or presentation fills the screen. Windows tracks this to hold back
/// notifications, and it covers borderless windows as well as exclusive full screen.
unsafe fn full_screen() -> bool {
    let mut state = 0;
    SHQueryUserNotificationState(&mut state) == 0
        && [QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, QUNS_PRESENTATION_MODE].contains(&state)
}

unsafe fn tick(hwnd: HWND) {
    update_tray(hwnd, false);
    note_active_app();
    let limit = AUTO_PCT.load(Relaxed);
    if limit == 0 || clean::memory().avail_pct() >= limit {
        LOW_TICKS.store(0, Relaxed);
        return;
    }
    // Low on two checks in a row, so a brief spike does not trigger a clean. In full
    // screen it waits, then cleans on the first check after leaving.
    if LOW_TICKS.fetch_add(1, Relaxed) >= 1 && GetTickCount64() >= NEXT_AUTO.load(Relaxed) && !full_screen() {
        start_clean(hwnd, true);
    }
}

pub struct State { pub busy: bool, pub last: String, pub auto: u32, pub level: u32, pub notify: bool, pub excluded: Vec<String> }

pub fn state() -> State {
    State {
        busy: BUSY.load(Relaxed),
        last: LAST.lock().unwrap().clone(),
        auto: AUTO_PCT.load(Relaxed),
        level: LEVEL.load(Relaxed),
        notify: NOTIFY.load(Relaxed),
        excluded: EXCLUDED.lock().unwrap().clone(),
    }
}

fn set_auto(pct: u32) {
    AUTO_PCT.store(pct, Relaxed);
    if pct > 0 {
        LEVEL.store(pct, Relaxed);
    }
    WAIT.store(COOLDOWN, Relaxed);
    NEXT_AUTO.store(0, Relaxed);
    save("AutoBelowPercent", &pct.to_string());
}

pub unsafe fn command(hwnd: HWND, cmd: Cmd, app: &str) {
    match cmd {
        Cmd::Clean => start_clean(hwnd, false),
        Cmd::ToggleAuto => set_auto(if AUTO_PCT.load(Relaxed) > 0 { 0 } else { LEVEL.load(Relaxed) }),
        Cmd::Level(p) => set_auto(p),
        Cmd::ToggleNotify => {
            let on = !NOTIFY.fetch_xor(true, Relaxed);
            save("Notify", if on { "1" } else { "0" });
        }
        Cmd::Exclude(_) => {
            let mut list = EXCLUDED.lock().unwrap();
            match list.iter().position(|a| a == app) {
                Some(i) => { list.remove(i); }
                None => list.push(app.to_string()),
            }
            save("Exclude", &list.join("|"));
        }
        Cmd::ToggleStartup => {
            let failed = if startup::enabled() {
                (!startup::disable()).then(|| "Could not remove the startup task".to_string())
            } else {
                startup::enable().err()
            };
            if let Some(e) = failed {
                balloon(hwnd, "Start with Windows", &e);
            }
        }
        Cmd::Update => {
            let target = hwnd as isize;
            update::start(move || unsafe { PostMessageW(target as HWND, WM_UPDATE, 0, 0); });
        }
        Cmd::Exit => { DestroyWindow(hwnd); }
        Cmd::Apps | Cmd::Back | Cmd::Keys | Cmd::KeysOff => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER if wp == TICK => tick(hwnd),
        WM_TIMER if wp == FOLLOW_UP => {
            KillTimer(hwnd, FOLLOW_UP);
            log(&format!("  one minute later: {} available", size(clean::memory().avail)));
        }
        WM_TRAY => match lp as u32 {
            WM_MBUTTONUP => start_clean(hwnd, false),
            WM_LBUTTONUP | WM_RBUTTONUP => panel::toggle(hwnd),
            _ => {}
        },
        WM_HOTKEY => start_clean(hwnd, false),
        WM_CLEANED => cleaned(hwnd, wp as u64, lp as u64),
        WM_SHOW_PANEL => panel::open(hwnd),
        WM_UPDATE => {
            panel::refresh();
            if !panel::is_open() && !update::busy() {
                balloon(hwnd, "MemLite update", &update::status());
            }
        }
        WM_DESTROY => {
            panel::close();
            Shell_NotifyIconW(NIM_DELETE, &nid(hwnd));
            PostQuitMessage(0);
        }
        m if m != 0 && m == TASKBAR_CREATED.load(Relaxed) => update_tray(hwnd, true),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

/// `/clean` (full) or `/gentle`: run once without the tray. `/verify` also logs a minute later.
fn command_line(args: &[String]) -> bool {
    let has = |s: &str| args.iter().any(|a| a.eq_ignore_ascii_case(s));
    let gentle = has("/gentle");
    if !gentle && !has("/clean") {
        return false;
    }
    unsafe { note_active_app() };
    let active = gentle.then(|| ACTIVE_APP.lock().unwrap().clone());
    let excluded = EXCLUDED.lock().unwrap().clone();
    let (before, after, steps) = clean::run(&excluded, active);
    let kind = if gentle { "gentle" } else { "full clean" };
    log(&format!("{kind}: {} | {steps}", change(&before, &after)));
    if has("/verify") {
        std::thread::sleep(std::time::Duration::from_millis(MIN));
        log(&format!("  one minute later: {} available", size(clean::memory().avail)));
    }
    true
}

fn main() {
    load_settings();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if command_line(&args) {
        return;
    }
    unsafe {
        // Opening it again shows the running copy; `/replace` swaps it for this one.
        let running = FindWindowW(w("MemLite").as_ptr(), null());
        if !running.is_null() {
            if !args.iter().any(|a| a.eq_ignore_ascii_case("/replace")) {
                AllowSetForegroundWindow(ASFW_ANY);
                PostMessageW(running, WM_SHOW_PANEL, 0, 0);
                return;
            }
            PostMessageW(running, WM_CLOSE, 0, 0);
            for _ in 0..50 {
                if IsWindow(running) == 0 {
                    break;
                }
                Sleep(100);
            }
        }
        let inst = GetModuleHandleW(null());
        let class = w("MemLite");
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = inst;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        // A hidden top-level window: message-only windows never hear TaskbarCreated.
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), class.as_ptr(), WS_POPUP, 0, 0, 0, 0, null_mut(), null_mut(), inst, null());
        if hwnd.is_null() {
            return;
        }
        let msg = RegisterWindowMessageW(w("TaskbarCreated").as_ptr());
        TASKBAR_CREATED.store(msg, Relaxed);
        ChangeWindowMessageFilterEx(hwnd, msg, MSGFLT_ALLOW, null_mut());
        update_tray(hwnd, true);
        hotkey::apply(hwnd);
        note_active_app();
        if args.iter().any(|a| a.eq_ignore_ascii_case("/updated")) {
            update::finish();
            *LAST.lock().unwrap() = format!("Updated to version {}", update::VERSION);
        }
        // Every 5 s, but let Windows batch the wake-up with others to save battery.
        SetCoalescableTimer(hwnd, TICK, 5000, None, 1000);
        if !args.iter().any(|a| a.eq_ignore_ascii_case("/tray")) {
            panel::open(hwnd);
        }
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&m);
        }
    }
}
