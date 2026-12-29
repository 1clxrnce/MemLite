//! The keyboard shortcut that runs a full clean from anywhere.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use windows_sys::Win32::{Foundation::HWND, UI::Input::KeyboardAndMouse::*};

const ID: i32 = 1;
/// Ctrl+Alt is AltGr on many keyboards, where most letters type something; K rarely does.
const DEFAULT: u32 = (MOD_CONTROL | MOD_ALT) << 8 | b'K' as u32;

/// Modifiers << 8 | key; 0 is off.
static KEYS: AtomicU32 = AtomicU32::new(DEFAULT);
static TAKEN: AtomicBool = AtomicBool::new(false);

pub fn load(saved: Option<String>) {
    if let Some(k) = saved.and_then(|s| s.parse().ok()) {
        KEYS.store(if k == 0 || allowed(k) { k } else { DEFAULT }, Relaxed);
    }
}

/// Registers the current keys. False when another app already owns them.
pub unsafe fn apply(hwnd: HWND) -> bool {
    release(hwnd);
    let k = KEYS.load(Relaxed);
    let ok = k == 0 || RegisterHotKey(hwnd, ID, k >> 8 | MOD_NOREPEAT, k & 255) != 0;
    TAKEN.store(!ok, Relaxed);
    ok
}

pub unsafe fn release(hwnd: HWND) {
    UnregisterHotKey(hwnd, ID);
}

/// Switches to other keys, or keeps the current ones if those are taken.
pub unsafe fn set(hwnd: HWND, keys: u32) -> bool {
    let old = KEYS.swap(keys, Relaxed);
    if apply(hwnd) {
        crate::save("Shortcut", &keys.to_string());
        return true;
    }
    KEYS.store(old, Relaxed);
    false
}

pub fn taken() -> bool {
    TAKEN.load(Relaxed)
}

/// The key just pressed together with the modifiers held down.
pub unsafe fn pressed(vk: u32) -> u32 {
    let held = |key: u16, flag: u32| if GetKeyState(key as i32) < 0 { flag } else { 0 };
    (held(VK_CONTROL, MOD_CONTROL) | held(VK_MENU, MOD_ALT) | held(VK_SHIFT, MOD_SHIFT)) << 8 | vk
}

pub fn is_modifier(vk: u32) -> bool {
    [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN].contains(&(vk as u16))
}

/// Two modifiers, or one with an F key, so everyday keys such as Ctrl+C stay free.
pub fn allowed(k: u32) -> bool {
    let (mods, vk) = (k >> 8, k & 255);
    let function = (VK_F1 as u32..=VK_F12 as u32).contains(&vk);
    let alt_f4 = mods == MOD_ALT && vk == VK_F4 as u32;
    mods < 8 && key(vk).is_some() && !alt_f4 && mods.count_ones() >= if function { 1 } else { 2 }
}

fn key(vk: u32) -> Option<String> {
    Some(match vk as u16 {
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        VK_F1..=VK_F12 => format!("F{}", vk - VK_F1 as u32 + 1),
        VK_SPACE => "Space".into(),
        VK_INSERT => "Ins".into(),
        VK_DELETE => "Del".into(),
        VK_HOME => "Home".into(),
        VK_END => "End".into(),
        _ => return None,
    })
}

/// "Ctrl+Alt+K", or None while the shortcut is off.
pub fn name() -> Option<String> {
    describe(KEYS.load(Relaxed))
}

fn describe(k: u32) -> Option<String> {
    let key = key(k & 255)?;
    let mods = [(MOD_CONTROL, "Ctrl+"), (MOD_ALT, "Alt+"), (MOD_SHIFT, "Shift+")];
    Some(mods.iter().filter(|(m, _)| k >> 8 & m != 0).map(|(_, n)| *n).collect::<String>() + &key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts() {
        let k = |mods: u32, vk: u16| mods << 8 | vk as u32;
        assert_eq!(describe(DEFAULT).as_deref(), Some("Ctrl+Alt+K"));
        assert_eq!(describe(k(MOD_CONTROL | MOD_ALT | MOD_SHIFT, VK_F12)).as_deref(), Some("Ctrl+Alt+Shift+F12"));
        assert_eq!(describe(0), None);
        assert!(allowed(DEFAULT) && allowed(k(MOD_CONTROL, VK_F9)));
        for bad in [k(MOD_CONTROL, b'C' as u16), k(MOD_ALT, VK_F4), k(0, VK_F5), k(MOD_CONTROL | MOD_ALT, VK_RETURN), k(8 | MOD_ALT, b'M' as u16), 0] {
            assert!(!allowed(bad), "{bad:#x}");
        }
    }
}
