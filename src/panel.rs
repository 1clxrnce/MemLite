//! The pop-up panel. Shapes are drawn straight into a bitmap (anti-aliased from their
//! distance functions) and text by GDI, so there is no UI framework to load.
//! The window exists only while it is open.
//!
//! The centrepiece is the machine's memory as 80 squares, filled column by column.
//! Twenty columns make each one 5%, so the auto-clean level is a whole number of them.
use crate::{clean, hotkey, size, startup, update, w, Cmd, State};
use std::{
    mem::size_of,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU64, Ordering::Relaxed},
        Mutex,
    },
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::{DwmExtendFrameIntoClientArea, DwmSetWindowAttribute}, Gdi::*},
    System::{LibraryLoader::GetModuleHandleW, Registry::*, SystemInformation::GetTickCount64},
    UI::{
        Controls::{MARGINS, WM_MOUSELEAVE}, HiDpi::GetDpiForSystem, Input::KeyboardAndMouse::*,
        WindowsAndMessaging::*,
    },
};

static PANEL: AtomicIsize = AtomicIsize::new(0);
static OWNER: AtomicIsize = AtomicIsize::new(0);
static CLOSED_AT: AtomicU64 = AtomicU64::new(0);
static HOVER: AtomicI32 = AtomicI32::new(-1);
static FOCUS: AtomicI32 = AtomicI32::new(-1);
static STARTS: AtomicBool = AtomicBool::new(false);
static GLASS: AtomicBool = AtomicBool::new(false);
/// The "Never clean" page is showing, and which of its apps is at the top.
static LISTING: AtomicBool = AtomicBool::new(false);
static SCROLL: AtomicI32 = AtomicI32::new(0);
static WHEEL: AtomicI32 = AtomicI32::new(0);
static APPS: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Waiting for new shortcut keys, and what to say meanwhile.
static ASKING: AtomicBool = AtomicBool::new(false);
static PROMPT: Mutex<&str> = Mutex::new("");
static ANIM: Mutex<Anim> = Mutex::new(Anim { used: 0.0, cached: 0.0, level: 15.0, on: [0.0; 3] });

const FRAME: usize = 2;
const WIDTH: f32 = 340.0;
const PAD: f32 = 20.0;
const COLS: usize = 20;
const CELLS: usize = COLS * 4;
const GRID_TOP: f32 = 106.0;
const BUTTON_TOP: f32 = 224.0;
const ROWS_TOP: f32 = 288.0;
const ROW: f32 = 40.0;
/// Choices for when automatic cleaning starts: percent of memory still available.
const LEVELS: [u32; 7] = [10, 15, 20, 25, 30, 40, 50];
const SEGMENT: f32 = 24.5;
const UPDATE_WIDTH: f32 = 72.0;
const KEYS_WIDTH: f32 = 124.0;
const HEIGHT: f32 = ROWS_TOP + 7.0 * ROW + 12.0;
const LIST_TOP: f32 = 84.0;
const LIST_ROWS: usize = ((HEIGHT - LIST_TOP - 12.0) / ROW) as usize;
const CACHE_SHADE: f32 = 0.42;

const REGULAR: &str = "Segoe UI Variable Text";
pub const SEMIBOLD: &str = "Segoe UI Variable Text Semibold";
const DISPLAY: &str = "Segoe UI Variable Display Semib";
const ICONS: &str = "Segoe Fluent Icons";

#[derive(Clone, Copy)]
struct Box2 { x: f32, y: f32, w: f32, h: f32 }

struct Theme { bg: u32, text: u32, dim: u32, accent: u32, on_accent: u32, warn: u32 }

/// What is on screen right now; each frame moves it towards the real state.
struct Anim { used: f32, cached: f32, level: f32, on: [f32; 3] }

// ---- drawing ----

/// A premultiplied ARGB bitmap. Pixels left at zero show the glass behind the window.
pub struct Canvas { dc: HDC, pub bmp: HBITMAP, old: HGDIOBJ, bits: *mut u32, w: i32, h: i32 }

fn blend(p: &mut u32, rgb: u32, a: f32) {
    let src = 0xFF00_0000 | rgb;
    *p = [24, 16, 8, 0].iter().fold(0, |out, s| {
        let v = (src >> s & 255) as f32 * a + (*p >> s & 255) as f32 * (1.0 - a);
        out | ((v + 0.5) as u32) << s
    });
}

/// Signed distance from a point to a rounded rectangle; negative is inside.
pub fn rounded(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let qx = (px - x - w / 2.0).abs() - w / 2.0 + r;
    let qy = (py - y - h / 2.0).abs() - h / 2.0 + r;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

impl Canvas {
    pub unsafe fn new(w: i32, h: i32) -> Option<Canvas> {
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -h;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        let dc = CreateCompatibleDC(null_mut());
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bmp.is_null() {
            DeleteDC(dc);
            return None;
        }
        SetBkMode(dc, TRANSPARENT as _);
        Some(Canvas { dc, bmp, old: SelectObject(dc, bmp), bits: bits as *mut u32, w, h })
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize)
        }
    }

    fn shape(&mut self, b: Box2, rgb: u32, alpha: f32, dist: impl Fn(f32, f32) -> f32) {
        let (w, h) = (self.w, self.h);
        let (x0, x1) = ((b.x as i32 - 1).max(0), ((b.x + b.w) as i32 + 2).min(w));
        let (y0, y1) = ((b.y as i32 - 1).max(0), ((b.y + b.h) as i32 + 2).min(h));
        let px = self.pixels();
        for y in y0..y1 {
            for x in x0..x1 {
                let cover = (0.5 - dist(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0) * alpha;
                if cover > 0.0 {
                    blend(&mut px[(y * w + x) as usize], rgb, cover);
                }
            }
        }
    }

    fn fill(&mut self, b: Box2, r: f32, rgb: u32, alpha: f32) {
        self.shape(b, rgb, alpha, |x, y| rounded(x, y, b.x, b.y, b.w, b.h, r));
    }

    fn outline(&mut self, b: Box2, r: f32, thick: f32, rgb: u32, alpha: f32) {
        self.shape(b, rgb, alpha, |x, y| {
            let d = rounded(x, y, b.x, b.y, b.w, b.h, r);
            d.max(-d - thick)
        });
    }

    /// GDI knows nothing about alpha, so draw white on black aside and use that as coverage.
    /// Returns the width of the text.
    pub unsafe fn text(&mut self, s: &str, rc: RECT, px: i32, face: &str, rgb: u32, flags: u32) -> i32 {
        let (tw, th) = (rc.right - rc.left, rc.bottom - rc.top);
        let Some(mut t) = Canvas::new(tw, th) else { return 0 };
        let font = CreateFontW(-px, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, ANTIALIASED_QUALITY as u32, 0, w(face).as_ptr());
        let old = SelectObject(t.dc, font);
        SetTextColor(t.dc, 0xFFFFFF);
        let text = w(s);
        let mut size: SIZE = std::mem::zeroed();
        GetTextExtentPoint32W(t.dc, text.as_ptr(), text.len() as i32 - 1, &mut size);
        let mut area = RECT { left: 0, top: 0, right: tw, bottom: th };
        DrawTextW(t.dc, text.as_ptr(), -1, &mut area, flags | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(t.dc, old);
        DeleteObject(font);
        let (w, h) = (self.w, self.h);
        let src = t.pixels();
        let dst = self.pixels();
        for y in rc.top.max(0)..rc.bottom.min(h) {
            for x in rc.left.max(0)..rc.right.min(w) {
                let c = src[((y - rc.top) * tw + x - rc.left) as usize] & 255;
                if c > 0 {
                    blend(&mut dst[(y * w + x) as usize], rgb, c as f32 / 255.0);
                }
            }
        }
        size.cx
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

// ---- theme ----

unsafe fn reg(path: &str, name: &str, out: &mut [u8]) -> bool {
    let mut len = out.len() as u32;
    RegGetValueW(HKEY_CURRENT_USER, w(path).as_ptr(), w(name).as_ptr(), RRF_RT_ANY, null_mut(), out.as_mut_ptr() as _, &mut len) == 0
}

/// Follows the Windows light/dark setting and accent colour.
unsafe fn theme() -> (bool, Theme) {
    let mut light = [0u8; 4];
    reg("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize", "AppsUseLightTheme", &mut light);
    let dark = match option_env!("MEMLITE_THEME") { // build-time override, for checking both looks
        Some(t) => t == "dark",
        None => light[0] == 0,
    };
    // Eight RGBA shades, lightest first; Windows uses a light one on dark and vice versa.
    let mut shades = [0u8; 32];
    let have = reg("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent", "AccentPalette", &mut shades);
    let i = if dark { 4 } else { 16 };
    let accent = match have {
        true => (shades[i] as u32) << 16 | (shades[i + 1] as u32) << 8 | shades[i + 2] as u32,
        false => if dark { 0x60CDFF } else { 0x005FB8 },
    };
    let luma = (accent >> 16 & 255) * 3 + (accent >> 8 & 255) * 6 + (accent & 255);
    let on_accent = if luma > 1400 { 0x000000 } else { 0xFFFFFF };
    (dark, if dark {
        Theme { bg: 0x242424, text: 0xFFFFFF, dim: 0xC8C8C8, accent, on_accent, warn: 0xFFA04D }
    } else {
        Theme { bg: 0xF3F3F3, text: 0x1A1A1A, dim: 0x565656, accent, on_accent, warn: 0xC75300 }
    })
}

// ---- motion ----

/// Respects "Animation effects" in Windows accessibility settings.
unsafe fn animated() -> bool {
    let mut on = 1i32;
    SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut _ as _, 0);
    on != 0
}

/// Squares in use, and squares in use or cached.
fn cells() -> (f32, f32) {
    let m = clean::memory();
    let part = |bytes: u64| bytes as f32 / m.total.max(1) as f32 * CELLS as f32;
    (part(m.total - m.avail), part(m.total - m.avail + m.cache))
}

/// Switch positions: automatic, notify, startup.
fn switches(st: &State) -> [f32; 3] {
    [st.auto > 0, st.notify, STARTS.load(Relaxed)].map(|b| b as u8 as f32)
}

/// Where a level sits along the choices, which are not evenly spaced: 35 is at 4.5.
fn place(level: f32) -> f32 {
    LEVELS.windows(2).map(|w| ((level - w[0] as f32) / (w[1] - w[0]) as f32).clamp(0.0, 1.0)).sum()
}

/// Moves one frame closer to the real state. False once everything has arrived.
unsafe fn step() -> bool {
    let st = crate::state();
    let mut a = ANIM.lock().unwrap();
    let instant = !animated();
    let mut moving = st.busy && !instant;
    let mut go = |v: &mut f32, to: f32, speed: f32, near: f32| {
        if instant || (to - *v).abs() < near {
            *v = to;
        } else {
            *v += (to - *v) * speed;
            moving = true;
        }
    };
    let (used, cached) = cells();
    go(&mut a.used, used, 0.11, 0.05);
    go(&mut a.cached, cached, 0.11, 0.05);
    go(&mut a.level, st.level as f32, 0.3, 0.05);
    let want = switches(&st);
    for (v, to) in a.on.iter_mut().zip(want) {
        go(v, to, 0.3, 0.01);
    }
    moving
}

// ---- layout ----

fn scale() -> f32 {
    unsafe { GetDpiForSystem() as f32 / 96.0 }
}

/// The settings: action, icon, label.
fn rows() -> Vec<(Cmd, &'static str, String)> {
    let mut r = vec![
        (Cmd::ToggleAuto, "\u{E823}", "Clean automatically".to_string()),
        (Cmd::Level(0), "", match crate::state().auto {
            0 => "Start below".into(),
            p => format!("Start below {p}%"),
        }),
    ];
    r.push((Cmd::Apps, "\u{E72E}", "Never clean".into()));
    let keys = match (ASKING.load(Relaxed), hotkey::taken()) {
        (true, _) => *PROMPT.lock().unwrap(),
        (_, true) => "Taken by another app",
        _ => "Shortcut to clean",
    };
    r.push((Cmd::Keys, "\u{E765}", keys.into()));
    r.push((Cmd::ToggleNotify, "\u{EA8F}", "Notify me after cleaning".into()));
    r.push((Cmd::ToggleStartup, "\u{E7F4}", "Start with Windows".into()));
    r.push((Cmd::Update, "\u{E895}", update::status()));
    r
}

/// Everything clickable, in tab order, in unscaled units.
fn targets() -> Vec<(Cmd, Box2)> {
    if LISTING.load(Relaxed) {
        let top = SCROLL.load(Relaxed) as f32;
        let row = |i: usize| Box2 { x: PAD - 10.0, y: LIST_TOP + (i as f32 - top) * ROW, w: WIDTH - 2.0 * PAD + 20.0, h: ROW };
        let apps = APPS.lock().unwrap().len();
        return std::iter::once((Cmd::Back, Box2 { x: PAD - 10.0, y: 12.0, w: 118.0, h: 28.0 }))
            .chain((0..apps).map(|i| (Cmd::Exclude(i), row(i))))
            .collect();
    }
    let mut t = vec![
        (Cmd::Exit, Box2 { x: WIDTH - PAD - 36.0, y: 12.0, w: 46.0, h: 28.0 }),
        (Cmd::Clean, Box2 { x: PAD, y: BUTTON_TOP, w: WIDTH - 2.0 * PAD, h: 40.0 }),
    ];
    for (i, (cmd, ..)) in rows().into_iter().enumerate() {
        let y = ROWS_TOP + i as f32 * ROW;
        if let Cmd::Level(_) = cmd {
            for (n, p) in LEVELS.into_iter().enumerate() {
                t.push((Cmd::Level(p), Box2 { x: WIDTH - PAD - SEGMENT * (LEVELS.len() - n) as f32, y: y + 6.0, w: SEGMENT, h: 28.0 }));
            }
        } else if let Cmd::Keys = cmd {
            let right = |x: f32, w: f32| Box2 { x: WIDTH - PAD - x, y: y + 6.0, w, h: 28.0 };
            if ASKING.load(Relaxed) {
                t.push((Cmd::KeysOff, right(130.0, 66.0)));
                t.push((Cmd::Keys, right(60.0, 60.0)));
            } else {
                t.push((Cmd::Keys, right(KEYS_WIDTH, KEYS_WIDTH)));
            }
        } else if let Cmd::Update = cmd {
            t.push((cmd, Box2 { x: WIDTH - PAD - UPDATE_WIDTH, y: y + 6.0, w: UPDATE_WIDTH, h: 28.0 }));
        } else {
            t.push((cmd, Box2 { x: PAD - 10.0, y, w: WIDTH - 2.0 * PAD + 20.0, h: ROW }));
        }
    }
    t
}

/// False for apps scrolled out of the list.
fn visible(cmd: Cmd, b: Box2) -> bool {
    !matches!(cmd, Cmd::Exclude(_)) || (b.y >= LIST_TOP && b.y < LIST_TOP + LIST_ROWS as f32 * ROW)
}

/// Moves the list by some rows, staying within it.
fn scroll(by: i32) {
    let last = APPS.lock().unwrap().len().saturating_sub(LIST_ROWS) as i32;
    SCROLL.store((SCROLL.load(Relaxed) + by).clamp(0, last), Relaxed);
}

fn hit(lp: LPARAM) -> i32 {
    let s = scale();
    let (x, y) = ((lp as i16) as f32 / s, ((lp >> 16) as i16) as f32 / s);
    targets().iter().position(|&(cmd, b)| visible(cmd, b) && x >= b.x && x < b.x + b.w && y >= b.y && y < b.y + b.h).map_or(-1, |i| i as i32)
}

/// An on/off switch at the right end of a row; `on` runs from 0 to 1.
fn switch(c: &mut Canvas, t: &Theme, s: f32, y: f32, on: f32, over: bool) {
    let sw = Box2 { x: (WIDTH - PAD - 40.0) * s, y: (y + 10.0) * s, w: 40.0 * s, h: 20.0 * s };
    c.fill(sw, sw.h / 2.0, t.text, 0.08 * (1.0 - on));
    c.outline(sw, sw.h / 2.0, s, t.dim, 0.8 * (1.0 - on));
    c.fill(sw, sw.h / 2.0, t.accent, on);
    let k = if over { 14.0 } else { 12.0 } * s;
    let cx = sw.x + sw.h / 2.0 + (sw.w - sw.h) * on;
    let knob = Box2 { x: cx - k / 2.0, y: sw.y + (sw.h - k) / 2.0, w: k, h: k };
    c.fill(knob, k / 2.0, if on > 0.5 { t.on_accent } else { t.dim }, 1.0);
}

/// "lenovo toolkit.exe" as "Lenovo Toolkit".
fn title(app: &str) -> String {
    let mut start = true;
    let upper = |ch: char| {
        let first = std::mem::replace(&mut start, ch == ' ');
        if first { ch.to_ascii_uppercase() } else { ch }
    };
    app.trim_end_matches(".exe").chars().map(upper).collect()
}

/// The "Never clean" page.
unsafe fn draw_list(c: &mut Canvas, t: &Theme, s: f32) {
    let rc = |x: f32, y: f32, w: f32, h: f32| RECT { left: (x * s) as i32, top: (y * s) as i32, right: ((x + w) * s) as i32, bottom: ((y + h) * s) as i32 };
    let px = |v: f32| (v * s).round() as i32;
    let excluded = crate::state().excluded;
    let apps = APPS.lock().unwrap().clone();
    let (hover, focus) = (HOVER.load(Relaxed), FOCUS.load(Relaxed));
    let note = if apps.is_empty() { "No apps are open right now." } else { "MemLite leaves the memory of these apps alone." };
    c.text(note, rc(PAD, 48.0, WIDTH - 2.0 * PAD, 24.0), px(12.0), REGULAR, t.dim, DT_LEFT);
    for (i, (cmd, b)) in targets().into_iter().enumerate() {
        if !visible(cmd, b) {
            continue;
        }
        let over = hover == i as i32;
        let area = Box2 { x: b.x * s, y: b.y * s, w: b.w * s, h: b.h * s };
        if over { c.fill(area, 6.0 * s, t.text, 0.06) }
        if let Cmd::Exclude(n) = cmd {
            c.text(&title(&apps[n]), rc(PAD, b.y, 240.0, ROW), px(13.0), REGULAR, t.text, DT_LEFT | DT_END_ELLIPSIS);
            switch(c, t, s, b.y, excluded.contains(&apps[n]) as u8 as f32, over);
        } else {
            c.text("\u{E72B}", rc(PAD, b.y, 16.0, b.h), px(12.0), ICONS, t.text, DT_LEFT);
            c.text("Never clean", rc(PAD + 22.0, b.y, 100.0, b.h), px(13.0), SEMIBOLD, t.text, DT_LEFT);
        }
        if focus == i as i32 {
            c.outline(area, 6.0 * s, 2.0 * s, t.text, 1.0);
        }
    }
    if apps.len() > LIST_ROWS {
        let track = LIST_ROWS as f32 * ROW;
        let part = |rows: usize| rows as f32 / apps.len() as f32 * track;
        let bar = Box2 { x: (WIDTH - 6.0) * s, y: (LIST_TOP + part(SCROLL.load(Relaxed) as usize)) * s, w: 3.0 * s, h: part(LIST_ROWS) * s };
        c.fill(bar, 1.5 * s, t.text, 0.35);
    }
}

unsafe fn draw(c: &mut Canvas) {
    let s = scale();
    let (_, t) = theme();
    let m = clean::memory();
    let st = crate::state();
    let (hover, focus) = (HOVER.load(Relaxed), FOCUS.load(Relaxed));
    let a = ANIM.lock().unwrap();
    let bx = |x: f32, y: f32, w: f32, h: f32| Box2 { x: x * s, y: y * s, w: w * s, h: h * s };
    let rc = |x: f32, y: f32, w: f32, h: f32| RECT { left: (x * s) as i32, top: (y * s) as i32, right: ((x + w) * s) as i32, bottom: ((y + h) * s) as i32 };
    let px = |v: f32| (v * s).round() as i32;
    let inner = WIDTH - 2.0 * PAD;

    // A light tint keeps text readable over any wallpaper; opaque when there is no glass.
    let clear = Box2 { x: 0.0, y: 0.0, w: c.w as f32, h: c.h as f32 };
    c.pixels().fill(0);
    c.fill(clear, 0.0, t.bg, if GLASS.load(Relaxed) { 0.68 } else { 1.0 });
    if LISTING.load(Relaxed) {
        return draw_list(c, &t, s);
    }

    c.text("MemLite", rc(PAD, 12.0, 200.0, 28.0), px(13.0), SEMIBOLD, t.text, DT_LEFT);
    let wide = c.text(&size(m.avail), rc(PAD, 44.0, 220.0, 54.0), px(40.0), DISPLAY, t.text, DT_LEFT);
    c.text("available", rc(PAD + 8.0 + wide as f32 / s, 64.0, 90.0, 24.0), px(14.0), REGULAR, t.dim, DT_LEFT);
    c.text(&format!("{}% used", m.used_pct), rc(WIDTH - PAD - 80.0, 64.0, 80.0, 24.0), px(14.0), REGULAR, t.dim, DT_RIGHT);

    // Memory squares: in use, then cache, then empty. The bar marks the reserve columns:
    // auto-clean starts when the squares in use reach them.
    let pitch = (inner + 3.0) / COLS as f32;
    let reserve = COLS - st.auto as usize / 5;
    let wave = if st.busy && animated() { GetTickCount64() as f32 % 1400.0 / 1400.0 } else { -1.0 };
    for i in 0..CELLS {
        let (col, row) = (i / 4, i % 4);
        let cell = bx(PAD + col as f32 * pitch, GRID_TOP + row as f32 * pitch, pitch - 3.0, pitch - 3.0);
        let r = 3.0 * s;
        let guarded = col >= reserve;
        let full = (a.used - i as f32).clamp(0.0, 1.0);
        let cached = (a.cached - i as f32).clamp(0.0, 1.0);
        c.fill(cell, r, t.text, (0.09 + (CACHE_SHADE - 0.09) * cached) * (1.0 - full));
        if full > 0.0 {
            // While cleaning, a soft dip travels across the squares in use.
            let at = wave * (a.used / 4.0 + 9.0) - 4.0;
            let dip = if wave < 0.0 { 0.0 } else { (1.0 - (col as f32 + row as f32 * 0.6 - at).abs() / 3.5).max(0.0) };
            c.fill(cell, r, if guarded { t.warn } else { t.accent }, full * (1.0 - 0.7 * dip));
        }
    }

    if st.auto > 0 {
        let x = PAD + reserve as f32 * pitch;
        c.fill(bx(x, GRID_TOP + 4.0 * pitch, WIDTH - PAD - x, 2.0), s, t.accent, 1.0);
    }

    // Key to the squares
    let mut x = PAD;
    for (name, bytes, rgb, alpha) in [
        ("In use", m.total - m.avail, t.accent, 1.0),
        ("Cache", m.cache, t.text, CACHE_SHADE),
        ("Empty", m.avail - m.cache, t.text, 0.09),
    ] {
        c.fill(bx(x, 180.0, 10.0, 10.0), 2.5 * s, rgb, alpha);
        let wide = c.text(&format!("{name} {}", size(bytes)), rc(x + 15.0, 175.0, 110.0, 20.0), px(12.0), REGULAR, t.dim, DT_LEFT);
        x += 15.0 + wide as f32 / s + 12.0;
    }

    let fresh = st.busy || !st.last.is_empty();
    let status = match (st.busy, fresh) {
        (true, _) => "Cleaning\u{2026}".into(),
        (_, true) => st.last.clone(),
        _ => format!("Each square is about {} MB", ((m.total / CELLS as u64 >> 20) + 5) / 10 * 10),
    };
    c.text(&status, rc(PAD, 197.0, inner, 20.0), px(12.0), if fresh { SEMIBOLD } else { REGULAR }, if fresh { t.text } else { t.dim }, DT_LEFT | DT_END_ELLIPSIS);

    c.fill(bx(0.0, 276.0, WIDTH, 1.0), 0.0, t.text, 0.09);

    let mut on = a.on.iter();
    for (i, (cmd, b)) in targets().into_iter().enumerate() {
        let over = hover == i as i32;
        let b2 = bx(b.x, b.y, b.w, b.h);
        let label = rc(b.x, b.y, b.w, b.h);
        match cmd {
            Cmd::Exit => {
                if over { c.fill(b2, 5.0 * s, t.text, 0.09) }
                c.text("Exit", label, px(13.0), REGULAR, t.dim, DT_CENTER);
            }
            Cmd::Clean => {
                if st.busy {
                    c.fill(b2, 8.0 * s, t.text, 0.09);
                } else {
                    c.fill(b2, 8.0 * s, t.accent, if over { 0.88 } else { 1.0 });
                }
                c.text("Clean now", label, px(14.0), SEMIBOLD, if st.busy { t.dim } else { t.on_accent }, DT_CENTER);
            }
            Cmd::Update | Cmd::Keys | Cmd::KeysOff => {
                let busy = matches!(cmd, Cmd::Update) && update::busy();
                let name = match cmd {
                    Cmd::Update => "Update".into(),
                    Cmd::KeysOff => "Turn off".into(),
                    _ if ASKING.load(Relaxed) => "Cancel".into(),
                    _ => hotkey::name().unwrap_or("Choose keys".into()),
                };
                c.fill(b2, 7.0 * s, t.text, if over && !busy { 0.15 } else { 0.08 });
                c.text(&name, label, px(12.0), SEMIBOLD, if busy { t.dim } else { t.text }, DT_CENTER);
            }
            Cmd::Apps => {
                if over { c.fill(b2, 6.0 * s, t.text, 0.06) }
                let count = match st.excluded.len() {
                    0 => "None".into(),
                    1 => "1 app".into(),
                    n => format!("{n} apps"),
                };
                c.text(&count, rc(WIDTH - PAD - 100.0, b.y, 82.0, b.h), px(12.0), REGULAR, t.dim, DT_RIGHT);
                c.text("\u{E76C}", rc(WIDTH - PAD - 14.0, b.y, 14.0, b.h), px(11.0), ICONS, t.dim, DT_RIGHT);
            }
            Cmd::Level(p) => {
                if p == LEVELS[0] {
                    // Track and sliding thumb sit under all the choices.
                    c.fill(bx(b.x, b.y, SEGMENT * LEVELS.len() as f32, b.h), 7.0 * s, t.text, 0.08);
                    if st.auto > 0 {
                        c.fill(bx(b.x + 2.0 + SEGMENT * place(a.level), b.y + 2.0, SEGMENT - 4.0, b.h - 4.0), 5.0 * s, t.accent, 1.0);
                    }
                }
                let picked = st.auto == p;
                let ink = if picked { t.on_accent } else if over { t.text } else { t.dim };
                c.text(&p.to_string(), label, px(12.0), if picked { SEMIBOLD } else { REGULAR }, ink, DT_CENTER);
            }
            _ => {
                if over { c.fill(b2, 6.0 * s, t.text, 0.06) }
                switch(c, &t, s, b.y, *on.next().unwrap_or(&0.0), over);
            }
        }
        if focus == i as i32 {
            c.outline(b2, 6.0 * s, 2.0 * s, t.text, 1.0);
        }
    }

    for (i, (cmd, icon, label)) in rows().into_iter().enumerate() {
        let y = ROWS_TOP + i as f32 * ROW;
        let ink = if matches!(cmd, Cmd::Level(_)) { t.dim } else { t.text };
        if !icon.is_empty() {
            c.text(icon, rc(PAD, y, 20.0, ROW), px(16.0), ICONS, t.text, DT_LEFT);
        }
        c.text(&label, rc(PAD + 32.0, y, match cmd {
            Cmd::Level(_) => 95.0,
            Cmd::Update => 188.0,
            Cmd::Keys => 136.0,
            _ => 215.0,
        }, ROW), px(13.0), REGULAR, ink, DT_LEFT | DT_END_ELLIPSIS);
    }
}

// ---- window ----

pub fn is_open() -> bool {
    PANEL.load(Relaxed) != 0
}

pub fn refresh() {
    let p = PANEL.load(Relaxed);
    if p != 0 {
        // The frame timer repaints until nothing is moving, then stops itself.
        unsafe { SetTimer(p as HWND, FRAME, 16, None) };
    }
}

pub unsafe fn close() {
    let p = PANEL.load(Relaxed);
    if p != 0 {
        DestroyWindow(p as HWND);
    }
}

/// Called on a tray click. Clicking the icon while open deactivates (and so closes)
/// the panel first, hence the short "just closed" check.
pub unsafe fn toggle(owner: HWND) {
    if !is_open() && GetTickCount64() - CLOSED_AT.load(Relaxed) > 250 {
        open(owner);
    }
}

pub unsafe fn open(owner: HWND) {
    if is_open() {
        SetForegroundWindow(PANEL.load(Relaxed) as HWND);
        return;
    }
    OWNER.store(owner as isize, Relaxed);
    HOVER.store(-1, Relaxed);
    FOCUS.store(-1, Relaxed);
    STARTS.store(startup::enabled(), Relaxed);
    update::reset();
    LISTING.store(false, Relaxed);
    ASKING.store(false, Relaxed);

    let st = crate::state();
    let mut a = Anim { used: 0.0, cached: 0.0, level: st.level as f32, on: switches(&st) };
    if !animated() {
        (a.used, a.cached) = cells();
    }
    *ANIM.lock().unwrap() = a;

    let inst = GetModuleHandleW(null());
    let class = w("MemLitePanel");
    let mut wc: WNDCLASSW = std::mem::zeroed();
    wc.lpfnWndProc = Some(wndproc);
    wc.hInstance = inst;
    wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
    wc.lpszClassName = class.as_ptr();
    RegisterClassW(&wc); // fails harmlessly when already registered

    let s = scale();
    let (cw, ch) = ((WIDTH * s) as i32, (HEIGHT * s) as i32);
    let mut area: RECT = std::mem::zeroed();
    SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut area as *mut _ as _, 0);
    let gap = (12.0 * s) as i32;
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST, class.as_ptr(), w("MemLite").as_ptr(), WS_POPUP,
        area.right - cw - gap, (area.bottom - ch - gap).max(area.top), cw, ch, null_mut(), null_mut(), inst, null(),
    );
    if hwnd.is_null() {
        return;
    }
    PANEL.store(hwnd as isize, Relaxed);
    let round = 2u32; // DWMWCP_ROUND on DWMWA_WINDOW_CORNER_PREFERENCE; also gives the shadow
    DwmSetWindowAttribute(hwnd, 33, &round as *const _ as _, 4);
    let (dark, _) = theme();
    let dark = dark as u32;
    DwmSetWindowAttribute(hwnd, 20, &dark as *const _ as _, 4); // DWMWA_USE_IMMERSIVE_DARK_MODE
    // Windows 11 glass (DWMSBT_TRANSIENTWINDOW), showing wherever we leave pixels clear.
    // Windows itself swaps in a solid colour when transparency effects are off.
    let glass = 3u32;
    let all = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
    let ok = DwmSetWindowAttribute(hwnd, 38, &glass as *const _ as _, 4) == 0 && DwmExtendFrameIntoClientArea(hwnd, &all) == 0;
    GLASS.store(ok, Relaxed);
    SetTimer(hwnd, 1, 1000, None);
    ShowWindow(hwnd, SW_SHOW);
    SetForegroundWindow(hwnd);
    refresh();
}

unsafe fn activate(i: i32) {
    let Some(&(cmd, _)) = targets().get(i.max(0) as usize).filter(|_| i >= 0) else { return };
    let owner = OWNER.load(Relaxed) as HWND;
    let asking = ASKING.load(Relaxed);
    if asking && !matches!(cmd, Cmd::KeysOff) {
        stop_asking();
    }
    match cmd {
        Cmd::Apps | Cmd::Back => turn_page(matches!(cmd, Cmd::Apps)),
        Cmd::KeysOff => {
            ASKING.store(false, Relaxed);
            hotkey::set(owner, 0);
        }
        Cmd::Keys if !asking => {
            // Let go of the current keys, so pressing them again reaches this window.
            hotkey::release(owner);
            *PROMPT.lock().unwrap() = "Press new keys";
            ASKING.store(true, Relaxed);
        }
        Cmd::Keys => {}
        _ => {
            let app = match cmd {
                Cmd::Exclude(n) => APPS.lock().unwrap()[n].clone(),
                _ => String::new(),
            };
            crate::command(owner, cmd, &app);
        }
    }
    if matches!(cmd, Cmd::ToggleStartup) {
        STARTS.store(startup::enabled(), Relaxed);
    }
    refresh();
}

/// Goes to the "Never clean" page or back. Apps already on the list come first, open or
/// not, so they can always be taken off.
fn turn_page(list: bool) {
    if list {
        let mut apps = crate::state().excluded;
        apps.sort();
        for app in clean::running_apps() {
            if !apps.contains(&app) {
                apps.push(app);
            }
        }
        *APPS.lock().unwrap() = apps;
    }
    LISTING.store(list, Relaxed);
    SCROLL.store(0, Relaxed);
    HOVER.store(-1, Relaxed);
    // Keep a keyboard user's place: the first app, or the row they came from.
    if FOCUS.load(Relaxed) >= 0 {
        let at = targets().iter().position(|(c, _)| matches!(c, Cmd::Apps | Cmd::Exclude(_))).unwrap_or(0);
        FOCUS.store(at as i32, Relaxed);
    }
}

unsafe fn stop_asking() {
    if ASKING.swap(false, Relaxed) {
        hotkey::apply(OWNER.load(Relaxed) as HWND);
    }
}

/// A key press while waiting for a new shortcut.
unsafe fn choose_keys(vk: u32) {
    if vk == VK_ESCAPE as u32 {
        stop_asking();
    } else if !hotkey::is_modifier(vk) {
        let keys = hotkey::pressed(vk);
        let owner = OWNER.load(Relaxed) as HWND;
        if !hotkey::allowed(keys) {
            *PROMPT.lock().unwrap() = "Try Ctrl+Alt+a letter";
        } else if hotkey::set(owner, keys) {
            ASKING.store(false, Relaxed);
        } else {
            *PROMPT.lock().unwrap() = "Taken, try others";
        }
    }
    refresh();
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            if let Some(mut c) = Canvas::new(rc.right, rc.bottom) {
                draw(&mut c);
                BitBlt(dc, 0, 0, c.w, c.h, c.dc, 0, 0, SRCCOPY);
            }
            EndPaint(hwnd, &ps);
        }
        WM_ERASEBKGND => return 1,
        WM_TIMER if wp == FRAME => {
            if !step() {
                KillTimer(hwnd, FRAME);
            }
            InvalidateRect(hwnd, null(), 0);
        }
        WM_TIMER => refresh(),
        WM_MOUSEMOVE => {
            let h = hit(lp);
            if HOVER.swap(h, Relaxed) != h {
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                TrackMouseEvent(&mut t);
                refresh();
            }
        }
        WM_MOUSELEAVE => {
            HOVER.store(-1, Relaxed);
            refresh();
        }
        WM_LBUTTONUP => {
            FOCUS.store(-1, Relaxed);
            activate(hit(lp));
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if ASKING.load(Relaxed) => choose_keys(wp as u32),
        WM_SYSKEYUP => {} // letting go of Alt would otherwise look for a menu bar
        WM_MOUSEWHEEL if LISTING.load(Relaxed) => {
            // Touchpads send many small steps, so carry over what is less than a row.
            let turned = WHEEL.load(Relaxed) + (wp >> 16) as i16 as i32;
            WHEEL.store(turned % 60, Relaxed);
            scroll(-turned / 60);
            HOVER.store(-1, Relaxed);
            refresh();
        }
        WM_KEYDOWN => {
            let n = targets().len() as i32;
            let f = FOCUS.load(Relaxed);
            let back = wp as u16 == VK_UP || wp as u16 == VK_LEFT || (wp as u16 == VK_TAB && GetKeyState(VK_SHIFT as i32) < 0);
            match wp as u16 {
                VK_ESCAPE if LISTING.load(Relaxed) => {
                    turn_page(false);
                    refresh();
                }
                VK_ESCAPE => close(),
                VK_RETURN | VK_SPACE => activate(f),
                VK_TAB | VK_DOWN | VK_RIGHT | VK_UP | VK_LEFT => {
                    // Start on "Clean now" rather than "Exit".
                    let next = if f < 0 { 1.min(n - 1) } else if back { (f + n - 1) % n } else { (f + 1) % n };
                    FOCUS.store(next, Relaxed);
                    if LISTING.load(Relaxed) && next > 0 {
                        let above = next - 1 - SCROLL.load(Relaxed);
                        scroll(above.min(0) + (above - LIST_ROWS as i32 + 1).max(0));
                    }
                    refresh();
                }
                _ => {}
            }
        }
        WM_ACTIVATE if wp & 0xFFFF == 0 => {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
        WM_DESTROY => {
            stop_asking();
            PANEL.store(0, Relaxed);
            CLOSED_AT.store(GetTickCount64(), Relaxed);
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_lands_on_each_level() {
        for (i, p) in LEVELS.into_iter().enumerate() {
            assert_eq!(place(p as f32), i as f32);
        }
        assert_eq!(place(35.0), 4.5);
    }
}
