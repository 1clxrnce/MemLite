//! The actual memory work. Each step returns a status that goes in the log.
use std::{ffi::c_void, mem::size_of, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::*,
    Security::*,
    Storage::FileSystem::*,
    System::{
        Diagnostics::ToolHelp::*, Memory::SetSystemFileCacheSize, ProcessStatus::*,
        RemoteDesktop::ProcessIdToSessionId, SystemInformation::*, IO::DeviceIoControl, Threading::*,
    },
};

#[link(name = "ntdll")]
extern "system" {
    fn NtSetSystemInformation(class: i32, info: *mut c_void, len: u32) -> i32;
}

const FILE_CACHE: i32 = 21;
const MEMORY_LIST: i32 = 80;
const COMBINE_MEMORY: i32 = 130;
const REGISTRY_RECONCILE: i32 = 155;
const EMPTY_WORKING_SETS: i32 = 2;
const FLUSH_MODIFIED: i32 = 3;
const PURGE_STANDBY: i32 = 4;
const PURGE_LOW_PRIORITY_STANDBY: i32 = 5;

#[derive(Clone, Copy)]
pub struct Mem {
    pub used_pct: u32,
    pub total: u64,
    pub avail: u64,
    /// The part of `avail` that Windows is using to cache files.
    pub cache: u64,
}

impl Mem {
    pub fn avail_pct(&self) -> u32 {
        (self.avail * 100 / self.total.max(1)) as u32
    }
}

pub fn memory() -> Mem {
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        GlobalMemoryStatusEx(&mut m);
        let mut p: PERFORMANCE_INFORMATION = std::mem::zeroed();
        K32GetPerformanceInfo(&mut p, size_of::<PERFORMANCE_INFORMATION>() as u32);
        let cache = (p.SystemCache * p.PageSize) as u64;
        Mem { used_pct: m.dwMemoryLoad, total: m.ullTotalPhys, avail: m.ullAvailPhys, cache: cache.min(m.ullAvailPhys) }
    }
}

fn wide_to_lower(w: &[u16]) -> String {
    let n = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..n]).to_lowercase()
}

unsafe fn enable_privilege(name: &str) -> bool {
    let mut token: HANDLE = null_mut();
    if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) == 0 {
        return false;
    }
    let mut tp: TOKEN_PRIVILEGES = std::mem::zeroed();
    tp.PrivilegeCount = 1;
    tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
    let ok = LookupPrivilegeValueW(std::ptr::null(), crate::w(name).as_ptr(), &mut tp.Privileges[0].Luid) != 0
        && AdjustTokenPrivileges(token, 0, &tp, 0, null_mut(), null_mut()) != 0
        // The call "succeeds" even when nothing was granted.
        && GetLastError() == ERROR_SUCCESS;
    CloseHandle(token);
    ok
}

unsafe fn memory_list(mut command: i32) -> i32 {
    NtSetSystemInformation(MEMORY_LIST, &mut command as *mut _ as *mut c_void, 4)
}

/// Lower-case path of a process and the memory that only it uses.
fn inspect(pid: u32) -> Option<(String, usize)> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
        let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        K32GetProcessMemoryInfo(h, &mut c, size_of::<PROCESS_MEMORY_COUNTERS>() as u32);
        CloseHandle(h);
        (ok != 0).then(|| (wide_to_lower(&buf), c.PagefileUsage))
    }
}

/// Lower-case image name of a process, e.g. "firefox.exe".
pub fn process_name(pid: u32) -> Option<String> {
    inspect(pid)?.0.rsplit('\\').next().map(str::to_string)
}

/// Smaller programs are helpers nobody would look for in a list.
const MIN_LISTED_BYTES: usize = 20 << 20;

/// Names of the signed-in user's running apps, largest first. Leaves out Windows itself.
pub fn running_apps() -> Vec<String> {
    let mut found: Vec<(String, usize)> = Vec::new();
    unsafe {
        let mut buf = [0u16; 260];
        GetWindowsDirectoryW(buf.as_mut_ptr(), 260);
        let windows = wide_to_lower(&buf) + "\\";
        let session = |pid: u32| {
            let mut s = u32::MAX;
            ProcessIdToSessionId(pid, &mut s);
            s
        };
        let (me, ours) = (GetCurrentProcessId(), session(GetCurrentProcessId()));
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return Vec::new();
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snap, &mut e);
        while more != 0 {
            let pid = e.th32ProcessID;
            if pid > 4 && pid != me && session(pid) == ours {
                if let Some((path, bytes)) = inspect(pid).filter(|(p, _)| !p.starts_with(&windows)) {
                    let name = path.rsplit('\\').next().unwrap_or_default();
                    match found.iter_mut().find(|(n, _)| n == name) {
                        Some((_, total)) => *total += bytes,
                        None => found.push((name.to_string(), bytes)),
                    }
                }
            }
            more = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    found.retain(|(_, bytes)| *bytes >= MIN_LISTED_BYTES);
    found.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
    found.into_iter().map(|(name, _)| name).collect()
}

/// Trimming these causes stutter or audio glitches, or pushes compressed memory to disk.
const NEVER: &[&str] = &[
    "dwm.exe", "audiodg.exe", "csrss.exe", "winlogon.exe", "lsass.exe", "smss.exe",
    "wininit.exe", "services.exe", "registry", "memory compression", "memlite.exe",
];
/// Below this, trimming costs more in page faults than it gives back.
const MIN_TRIM_BYTES: usize = 10 << 20;

/// Empty the working set of each process that `keep` does not protect.
unsafe fn trim_each(min_bytes: usize, keep: impl Fn(&String) -> bool) -> String {
    if !enable_privilege("SeDebugPrivilege") {
        return "no privilege".into();
    }
    let (mut done, mut refused) = (0, 0);
    let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
    if snap == INVALID_HANDLE_VALUE {
        return "no process list".into();
    }
    let mut e: PROCESSENTRY32W = std::mem::zeroed();
    e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut more = Process32FirstW(snap, &mut e);
    while more != 0 {
        if e.th32ProcessID > 4 && !keep(&wide_to_lower(&e.szExeFile)) {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA, 0, e.th32ProcessID);
            if h.is_null() {
                refused += 1; // protected process: expected
            } else {
                let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
                K32GetProcessMemoryInfo(h, &mut c, size_of::<PROCESS_MEMORY_COUNTERS>() as u32);
                if c.WorkingSetSize >= min_bytes {
                    if K32EmptyWorkingSet(h) != 0 { done += 1 } else { refused += 1 }
                }
                CloseHandle(h);
            }
        }
        more = Process32NextW(snap, &mut e);
    }
    CloseHandle(snap);
    format!("{done} trimmed, {refused} refused")
}

/// Empty working sets. With no exclusions Windows does every process in one call;
/// otherwise go one by one and leave the excluded apps alone.
unsafe fn empty_working_sets(excluded: &[String]) -> String {
    if !excluded.is_empty() {
        return trim_each(0, |name| excluded.contains(name));
    }
    match enable_privilege("SeProfileSingleProcessPrivilege") {
        true => format!("{:#x}", memory_list(EMPTY_WORKING_SETS)),
        false => "no privilege".into(),
    }
}

/// Flush the system file cache: the same request through both interfaces.
unsafe fn flush_file_cache() -> String {
    if !enable_privilege("SeIncreaseQuotaPrivilege") {
        return "no privilege".into();
    }
    let mut info = [0i64; 9]; // SYSTEM_FILECACHE_INFORMATION, x64
    info[3] = -1; // minimum working set
    info[4] = -1; // maximum working set
    let st = NtSetSystemInformation(FILE_CACHE, info.as_mut_ptr() as *mut c_void, size_of_val(&info) as u32);
    if st != 0 {
        return format!("{st:#x}");
    }
    format!("{st:#x}/{}", SetSystemFileCacheSize(usize::MAX, usize::MAX, 0) != 0)
}

/// Write dirty file data on every fixed drive to disk.
unsafe fn flush_drives() -> String {
    let mut out = String::new();
    let mask = GetLogicalDrives();
    for i in 0..26u8 {
        let letter = (b'A' + i) as char;
        if mask & (1 << i) == 0 || GetDriveTypeW(crate::w(&format!("{letter}:\\")).as_ptr()) != 3 {
            continue; // 3 = DRIVE_FIXED
        }
        let h = CreateFileW(
            crate::w(&format!("\\\\.\\{letter}:")).as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_NO_BUFFERING,
            null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            continue;
        }
        // WinMemoryCleaner sends these two control codes and ignores the outcome.
        let (mut byte, mut got) = (0u8, 0u32);
        let a = DeviceIoControl(h, 589_832, &mut byte as *mut _ as _, 1, null_mut(), 0, &mut got, null_mut());
        let b = DeviceIoControl(h, 589_828, null_mut(), 0, null_mut(), 0, &mut got, null_mut());
        out += &format!("{letter}:{}({a}{b}) ", FlushFileBuffers(h) != 0);
        CloseHandle(h);
    }
    out.trim_end().into()
}

/// Full clean: the same seven areas, calls and order as WinMemoryCleaner.
/// A step that fails is logged and does not stop the ones after it.
unsafe fn full(excluded: &[String]) -> String {
    let mut log = format!("working sets={}", empty_working_sets(excluded));
    log += &format!(" | file cache={}", flush_file_cache());
    let profile = enable_privilege("SeProfileSingleProcessPrivilege");
    log += &format!(" | privilege={profile}");
    log += &format!(" | modified={:#x}", memory_list(FLUSH_MODIFIED));
    log += &format!(" | standby={:#x}", memory_list(PURGE_STANDBY));
    let mut combine = [0usize; 3]; // { event handle, pages combined, flags }
    let st = NtSetSystemInformation(COMBINE_MEMORY, combine.as_mut_ptr() as *mut c_void, 24);
    log += &format!(" | combine={st:#x}");
    log += &format!(" | registry={:#x}", NtSetSystemInformation(REGISTRY_RECONCILE, null_mut(), 0));
    log + &format!(" | drives={}", flush_drives())
}

/// Gentle clean, for automatic use: trims background apps but not the one in front,
/// saves their changed pages, and drops only the least useful file cache.
unsafe fn gentle(excluded: &[String], active: &String) -> String {
    let trimmed = trim_each(MIN_TRIM_BYTES, |n| NEVER.contains(&n.as_str()) || n == active || excluded.contains(n));
    let profile = enable_privilege("SeProfileSingleProcessPrivilege");
    format!(
        "{trimmed}, kept {active} | privilege={profile} | modified={:#x} | low standby={:#x}",
        memory_list(FLUSH_MODIFIED),
        memory_list(PURGE_LOW_PRIORITY_STANDBY)
    )
}

/// `active` is the app in front for a gentle clean, or None for a full one.
pub fn run(excluded: &[String], active: Option<String>) -> (Mem, Mem, String) {
    unsafe {
        let before = memory();
        let started = GetTickCount64();
        let log = match &active {
            Some(app) => gentle(excluded, app),
            None => full(excluded),
        };
        (before, memory(), format!("{log} | took={}ms", GetTickCount64() - started))
    }
}
