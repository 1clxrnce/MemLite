//! The Update button: asks GitHub for the newest release, swaps the exe and reopens it.
//! Downloads go through Windows' own curl.exe, so MemLite loads no networking code,
//! and nothing goes online until the button is clicked.
use std::{
    fs,
    io::{Error, Read, Result},
    os::windows::{fs::OpenOptionsExt, process::CommandExt},
    path::Path,
    process::{Command, Stdio},
    sync::Mutex,
    time::Duration,
};
use windows_sys::Win32::{Storage::FileSystem::FILE_SHARE_READ, System::Threading::CREATE_NO_WINDOW};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES: &str = "https://github.com/1clxrnce/MemLite/releases";

#[derive(Clone, PartialEq)]
enum Step { Idle, Checking, Downloading(String), Latest, Failed(&'static str) }

static STEP: Mutex<Step> = Mutex::new(Step::Idle);

pub fn busy() -> bool {
    matches!(*STEP.lock().unwrap(), Step::Checking | Step::Downloading(_))
}

/// Forgets the last result, so a newly opened panel shows the plain version.
pub fn reset() {
    if !busy() {
        *STEP.lock().unwrap() = Step::Idle;
    }
}

pub fn status() -> String {
    match &*STEP.lock().unwrap() {
        Step::Idle => format!("Version {VERSION}"),
        Step::Checking => "Checking for updates\u{2026}".into(),
        Step::Downloading(v) => format!("Downloading version {v}\u{2026}"),
        Step::Latest => format!("Version {VERSION} is the latest"),
        Step::Failed(why) => why.to_string(),
    }
}

/// Runs in the background; `changed` is called whenever `status` has something new.
pub fn start(changed: impl Fn() + Send + 'static) {
    {
        let mut step = STEP.lock().unwrap();
        if matches!(*step, Step::Checking | Step::Downloading(_)) {
            return;
        }
        *step = Step::Checking;
    }
    std::thread::spawn(move || {
        let set = |s: Step| {
            *STEP.lock().unwrap() = s;
            changed();
        };
        let Some(newest) = newest() else { return set(Step::Failed("Couldn't reach GitHub")) };
        if parse(&newest) <= parse(VERSION) {
            return set(Step::Latest);
        }
        set(Step::Downloading(newest.clone()));
        let url = format!("{RELEASES}/download/v{newest}/MemLite.exe");
        // curl fails on a cut-off download; the rest catches a page sent instead of a program.
        let exe = curl(&["--location", &url]).filter(|b| b.len() > 100_000 && b.starts_with(b"MZ"));
        let Some(exe) = exe else { return set(Step::Failed("Couldn't download the update")) };
        if let Err(e) = install(&exe) {
            crate::log(&format!("update to {newest} failed: {e}"));
            return set(Step::Failed("Couldn't install the update"));
        }
        // The new copy closes this one as it starts.
        crate::log(&format!("updated {VERSION} -> {newest}"));
    });
}

/// "1.2.3" as numbers, so 1.10 is newer than 1.9. Anything else is refused.
fn parse(v: &str) -> Option<[u32; 3]> {
    let mut parts = v.split('.').map(|p| p.parse().ok());
    let out = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(out)
}

/// The "latest" page redirects to the newest release, whose address ends in its version.
fn newest() -> Option<String> {
    let page = curl(&["--head", "--output", "NUL", "--write-out", "%{redirect_url}", &format!("{RELEASES}/latest")])?;
    let version = String::from_utf8(page).ok()?.trim().strip_prefix(&format!("{RELEASES}/tag/v"))?.to_string();
    parse(&version).map(|_| version)
}

/// MemLite is elevated, so curl must ignore the user's .curlrc (`-q`, which has to come
/// first) and environment: other programs can edit both to redirect the download.
fn curl(args: &[&str]) -> Option<Vec<u8>> {
    let system = crate::startup::system_dir();
    let out = Command::new(system.join("curl.exe"))
        .args(["-q", "--silent", "--fail", "--proto", "=https", "--connect-timeout", "15", "--max-time", "180"])
        .args(args)
        .env_clear()
        .env("SystemRoot", system.parent()?)
        .current_dir(&system)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

/// Windows lets a running exe be renamed but not overwritten, so move it aside first.
fn install(new: &[u8]) -> Result<()> {
    let exe = std::env::current_exe()?;
    let old = exe.with_extension("old");
    let _ = fs::remove_file(&old);
    fs::rename(&exe, &old)?;
    let done = fs::write(&exe, new).and_then(|_| launch(&exe, new));
    if done.is_err() {
        let _ = fs::remove_file(&exe);
        let _ = fs::rename(&old, &exe);
    }
    done
}

/// The new copy starts elevated without asking, so hold the file against changes while
/// checking that it is still exactly what was downloaded.
fn launch(exe: &Path, new: &[u8]) -> Result<()> {
    let mut file = fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(exe)?;
    let mut now = Vec::with_capacity(new.len());
    file.read_to_end(&mut now)?;
    if now != new {
        return Err(Error::other("the file changed after downloading"));
    }
    Command::new(exe).args(["/replace", "/updated"]).spawn().map(|_| ())
}

/// First start after an update: bring the startup copy along and remove the old exe.
pub fn finish() {
    if crate::startup::enabled() {
        if let Err(e) = crate::startup::install() {
            crate::log(&format!("startup copy not updated: {e}"));
        }
    }
    std::thread::spawn(|| {
        let Ok(old) = std::env::current_exe().map(|p| p.with_extension("old")) else { return };
        // The previous copy may need a moment to exit.
        for _ in 0..50 {
            if !old.exists() || fs::remove_file(&old).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(parse("1.10.0") > parse("1.9.9"));
        assert!(parse("1.1.0") > parse("1.0.0"));
        assert!(parse(VERSION).is_some());
        for bad in ["", "1.0", "1.0.0.0", "1.0.x", "1.0.0/../x", "v1.0.0"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
