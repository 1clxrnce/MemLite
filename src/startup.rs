//! "Start with Windows": an elevated logon task pointing at a copy in Program Files.
//! The copy matters: an auto-elevated exe must not sit where any program can replace it.
use std::{os::windows::process::CommandExt, path::PathBuf, process::Command, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::ConvertSidToStringSidW, *},
    System::{
        Com::CoTaskMemFree, Registry::*, SystemInformation::GetSystemDirectoryW, Threading::*,
    },
    UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath},
};

const TASK: &str = "MemLite";

unsafe fn from_wide(p: *const u16) -> String {
    let mut n = 0;
    while *p.add(n) != 0 {
        n += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
}

fn install_dir() -> Option<PathBuf> {
    unsafe {
        let mut p = null_mut();
        let ok = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, 0, null_mut(), &mut p) == 0;
        let dir = ok.then(|| PathBuf::from(from_wide(p)).join("MemLite"));
        CoTaskMemFree(p as _);
        dir
    }
}

fn user_sid() -> Option<String> {
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut buf = [0u64; 32];
        let mut len = 0;
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr() as _, 256, &mut len);
        CloseHandle(token);
        let mut s = null_mut();
        if ok == 0 || ConvertSidToStringSidW((*(buf.as_ptr() as *const TOKEN_USER)).User.Sid, &mut s) == 0 {
            return None;
        }
        let sid = from_wide(s);
        LocalFree(s as _);
        Some(sid)
    }
}

pub fn system_dir() -> PathBuf {
    let mut buf = [0u16; 260];
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), 260) } as usize;
    String::from_utf16_lossy(&buf[..n]).into()
}

fn schtasks(args: &[&str]) -> bool {
    Command::new(system_dir().join("schtasks.exe"))
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .is_ok_and(|s| s.success())
}

pub fn enabled() -> bool {
    unsafe {
        let path = crate::w("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Schedule\\TaskCache\\Tree\\MemLite");
        let mut key = null_mut();
        let ok = RegOpenKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, KEY_READ, &mut key) == 0;
        if ok {
            RegCloseKey(key);
        }
        ok
    }
}

pub fn disable() -> bool {
    schtasks(&["/Delete", "/TN", TASK, "/F"])
}

/// Copies this exe to Program Files, unless it is already running from there.
pub fn install() -> Result<PathBuf, String> {
    let dir = install_dir().ok_or("Program Files not found")?;
    let exe = dir.join("MemLite.exe");
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if !me.to_string_lossy().eq_ignore_ascii_case(&exe.to_string_lossy()) {
        std::fs::copy(&me, &exe).map_err(|e| format!("Could not copy to Program Files: {e}"))?;
    }
    Ok(exe)
}

pub fn enable() -> Result<(), String> {
    let exe = install()?;
    let sid = user_sid().ok_or("Could not read the current user")?;
    // Task defaults refuse to start on battery and kill the task after 3 days; override both.
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
<Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{sid}</UserId></LogonTrigger></Triggers>
<Principals><Principal id="A"><UserId>{sid}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><Priority>7</Priority></Settings>
<Actions Context="A"><Exec><Command>"{}"</Command><Arguments>/tray</Arguments></Exec></Actions>
</Task>"#,
        exe.display()
    );
    let file = exe.with_file_name("task.xml");
    let bytes: Vec<u8> = std::iter::once(0xFEFFu16).chain(xml.encode_utf16()).flat_map(u16::to_le_bytes).collect();
    std::fs::write(&file, bytes).map_err(|e| e.to_string())?;
    let ok = schtasks(&["/Create", "/TN", TASK, "/XML", &file.to_string_lossy(), "/F"]);
    let _ = std::fs::remove_file(&file);
    if ok { Ok(()) } else { Err("Windows refused to create the startup task".into()) }
}
