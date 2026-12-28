# MemLite

A tiny memory cleaner that sits by the clock. Written in Rust, one exe, no installer.

- **Click the icon** to open the panel. **Middle-click** to clean straight away.
- **The squares** are your memory, about 100 MB each on an 8 GB PC. Filled ones are in use. The tinted
  columns on the right are the reserve: auto-clean starts when use reaches them.
- **Clean now** runs the same seven steps, in the same order, as WinMemoryCleaner.
- **Clean automatically** is gentler: it skips the app in front and keeps most of the file cache.
  It runs when available RAM stays below the chosen level, at most every 5 minutes.
- **Never clean** protects the app you were last using, for both kinds of clean.
- **Start with Windows** copies the exe to `C:\Program Files\MemLite` and adds a startup task.
  Turning it off removes the task; delete the folder yourself if you want it gone.

Each clean is recorded in `MemLite.log` next to the exe. Settings are in `HKCU\Software\MemLite`.
From a command line: `/clean`, `/gentle`, `/tray` (start hidden), `/replace` (swap a running copy).

Build with `cargo build --release`. If the folder path is very long, set `CARGO_TARGET_DIR` to a short one.
