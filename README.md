<p align="center">
  <img src="assets/banner.svg" alt="MemLite. Illustration of a clean: cache squares and some in-use squares turn empty." width="100%">
</p>

MemLite is a small memory cleaner for Windows 11. It clears the file cache Windows keeps in RAM and takes back memory from apps that aren't using it. It is one 400 KB program written in Rust, and it uses about 2.5 MB of memory itself.

<p align="center">
  <img src="assets/panel-dark.png" alt="MemLite panel in dark mode, showing memory as squares split into in use, cache and empty" width="340">
  &nbsp;&nbsp;
  <img src="assets/panel-light.png" alt="MemLite panel in light mode" width="340">
</p>

## See the cache go

<p align="center">
  <img src="assets/cache.svg" alt="Illustration of memory before and after a clean. The grey cache squares are almost all gone afterwards." width="100%">
</p>

The panel draws your memory as 80 squares. On an 8 GB PC, each one is about 100 MB.

| Square | Meaning | After **Clean now** |
|---|---|---|
| Blue | In use by apps and Windows | Fewer, as idle memory is taken back |
| Grey | Cache: files Windows keeps in RAM in case they are needed again | Mostly gone |
| Faint | Empty | More |

When it finishes, the panel tells you how much was freed and how much of the cache was cleared. (The banner and the picture above are illustrations. The panel shows your real numbers.)

## What Clean now clears

Seven steps, in this order:

| | Step | Cache? |
|---|---|---|
| 1 | Empties the working sets of running apps | |
| 2 | Flushes the system file cache | Yes |
| 3 | Writes changed pages to disk so their memory can be reused | |
| 4 | Clears the standby list, where Windows keeps cached files | Yes |
| 5 | Combines identical memory pages | |
| 6 | Tidies the registry cache | Yes |
| 7 | Flushes unsaved file data on each fixed drive | Yes |

## Results

Full cleans on a laptop with 8 GB of RAM, in everyday use:

| Available before | Right after | One minute later |
|---|---|---|
| 4.0 GB | 5.6 GB | 4.6 GB |
| 3.8 GB | 5.4 GB | 4.1 GB |

Some memory always comes back, because apps reload what they need. Windows also counts cache as available memory, so clearing it does not raise that number by itself. Apps may open a little slower right after a full clean.

## Use it

- **Click the icon** by the clock to open the panel. **Middle-click** it to clean straight away.
- **Clean automatically** runs when available memory stays below the level you pick, at most every 5 minutes. The line under the squares marks that level. It is gentler than **Clean now**: it skips the app in front and keeps most of the cache.
- **Never clean** protects the app you were just using.
- **Start with Windows** copies MemLite to `C:\Program Files\MemLite` and adds a startup task. Turning it off removes the task.

MemLite asks for administrator rights because Windows only lets administrators clear these areas. It makes no network connections. Each clean is recorded in `MemLite.log`, next to the program.

## Build it

You need [Rust](https://rustup.rs) and the Visual Studio C++ build tools.

```powershell
git clone https://github.com/1clxrnce/MemLite.git
cd MemLite
cargo build --release
```

The program is then at `target\release\MemLite.exe`.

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

## Credits

The full clean follows the same steps as [WinMemoryCleaner](https://github.com/IgorMundstein/WinMemoryCleaner) by Igor Mundstein. MemLite's code is written from scratch.
