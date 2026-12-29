<p align="center">
  <img src="assets/banner.svg" alt="MemLite. Clears cached and idle memory on Windows, from a tiny icon by the clock." width="100%">
</p>

<p align="center">
  <a href="https://github.com/1clxrnce/MemLite/releases/latest/download/MemLite.exe"><img src="assets/download.svg" alt="Download MemLite for Windows" height="60"></a>
</p>

<p align="center">
  Free, about 440 KB, for Windows 11. Nothing to install: just open it.<br>
  <a href="https://github.com/1clxrnce/MemLite/releases">All versions</a>
</p>

<p align="center">
  <img src="assets/panel-dark.png" alt="MemLite panel in dark mode" width="47%">
  <img src="assets/panel-light.png" alt="MemLite panel in light mode" width="47%">
</p>

## What it does

- **Clears the cache** that Windows keeps in memory, and takes back memory from idle apps.
- **Shows you the result**, with your memory drawn as squares: in use, cache and empty.
- **Cleans by itself** when memory runs low, without touching the app you're using. In full-screen games and videos it waits until you're done.
- **Skips the apps you choose**, from a list of what's running.
- **Stays small**, using about 2.5 MB of memory.
- **Updates in one click**, with the Update button at the bottom of the panel.

## A real clean

<p align="center">
  <img src="assets/cache.svg" alt="A real clean on an 8 GB laptop. Before: 5.6 GB in use and 2.1 GB of cache. After: 3.0 GB in use and 20 MB of cache." width="100%">
</p>

On an 8 GB laptop, available memory went from **2.2 GB to 4.8 GB**. A minute later it was 3.6 GB, because apps reload what they need. They may open a little slower right after a clean.

## How to use it

1. Open `MemLite.exe` and allow administrator access. Windows requires it for clearing memory.
2. Click the MemLite icon by the clock, then **Clean now**. You can also middle-click the icon, or press **Ctrl+Alt+K** from anywhere. Change those keys or turn them off in the panel.
3. Turn on **Start with Windows** if you want to keep it running.

If Windows shows "Windows protected your PC", it is because the program isn't code-signed. Choose **More info**, then **Run anyway**, or build it yourself below.

## More

<details>
<summary>What Clean now clears</summary>

1. Working sets of running apps
2. System file cache
3. Modified pages, written to disk so their memory can be reused
4. Standby list, where Windows keeps cached files
5. Identical memory pages, combined into one
6. Registry cache
7. Unsaved file data on each fixed drive, written to disk

**Clean automatically** is gentler. It skips the app in front and keeps most of the cache.

Apps on your **Never clean** list keep their own memory in both. The file cache is shared by everything, so it is still cleared.

</details>

<details>
<summary>Build it yourself</summary>

You need [Rust](https://rustup.rs) and the Visual Studio C++ build tools.

```powershell
git clone https://github.com/1clxrnce/MemLite.git
cd MemLite
cargo build --release
```

The program is then at `target\release\MemLite.exe`.

</details>

<details>
<summary>Command line options</summary>

| Option | What it does |
|---|---|
| `/clean` | Runs one full clean and exits |
| `/gentle` | Runs one gentle clean and exits |
| `/verify` | With either of those, also records available memory a minute later |
| `/tray` | Starts without opening the panel |
| `/replace` | Closes a running copy and takes its place |

</details>

<details>
<summary>Files, settings and removal</summary>

- Each clean is recorded in `MemLite.log`, next to the program.
- MemLite only goes online when you click **Update**. It then checks this page for a newer version, downloads it and reopens.
- **Start with Windows** copies MemLite to `C:\Program Files\MemLite` and adds a startup task.
- To remove MemLite, turn that switch off, click **Exit**, then delete the program and that folder.

</details>

The full clean follows the same steps as [WinMemoryCleaner](https://github.com/IgorMundstein/WinMemoryCleaner) by Igor Mundstein. MemLite's code is written from scratch.
