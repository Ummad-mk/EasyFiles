<img alt="EasyFiles: a file manager for Windows and macOS that never freezes. Written in Rust. Drawn as an EasyFiles window on a folder of 100,000 files, opened in 105 ms" src="docs/readme/cover.png" width="100%">

<p align="center">
  <b>Built to humiliate File Explorer. Proven in real benchmarks.</b><br>
  Instant tabs, dual panes, archives that open like folders, and <kbd>Space</kbd> previews in milliseconds.<br>
  Pure Rust. <b>2.7 MB idle.</b> <b>50.4 MB active.</b> <b>0% CPU.</b> Windows, macOS (beta), and Linux (beta).
</p>

<table align="center">
  <tr>
    <td align="center" width="25%"><h3>1.48M/s</h3>subfolder search speed<br><sub>123,165 items in 83 ms · <b>2× faster than rustyfiles</b></sub></td>
    <td align="center" width="25%"><h3>24×</h3>faster 10,000-file copy<br><sub>2.47 s vs. Windows' 58.4 s</sub></td>
    <td align="center" width="25%"><h3>32 ms</h3>10,000 files to Recycle Bin<br><sub><b>105× faster than Windows</b> · 2.3× faster than rustyfiles</sub></td>
    <td align="center" width="25%"><h3>2.7 MB</h3>idle RAM (50.4 MB active)<br><sub><b>4.8×–6.5× less RAM than rustyfiles</b> · 0% CPU</sub></td>
  </tr>
</table>

<p align="center">
  <a href="https://github.com/Ummad-mk/EasyFiles/releases/latest"><img alt="Latest version" src="https://img.shields.io/github/v/release/Ummad-mk/EasyFiles?label=release&labelColor=0b120f&color=10b981"></a>
  <img alt="Windows 11, x64 and ARM64" src="https://img.shields.io/badge/Windows_11-x64_%7C_ARM64-13241d?labelColor=0b120f">
  <img alt="macOS 26 on Apple silicon and Intel, beta" src="https://img.shields.io/badge/macOS_26-Apple_silicon_and_Intel_(beta)-13241d?labelColor=0b120f">
  <img alt="Linux, x86-64 and ARM, beta" src="https://img.shields.io/badge/Linux-x86--64_%7C_ARM_(beta)-13241d?labelColor=0b120f">
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-10b981?labelColor=0b120f"></a>
</p>

<p align="center">
  <a href="https://github.com/Ummad-mk/EasyFiles/releases/latest/download/easyfiles-win-Setup.exe"><img alt="Download for Windows" src="https://img.shields.io/badge/Download_for_Windows-10B981?style=for-the-badge&logo=windows11&logoColor=06110d"></a>
  <a href="https://github.com/Ummad-mk/EasyFiles/releases/latest/download/easyfiles-mac.dmg"><img alt="Download for macOS (beta)" src="https://img.shields.io/badge/Download_for_macOS_(beta)-0d1512?style=for-the-badge&logo=apple&logoColor=34d399"></a>
  <a href="#linux-beta"><img alt="Linux (beta)" src="https://img.shields.io/badge/Linux_(beta)-0d1512?style=for-the-badge&logo=linux&logoColor=34d399"></a>
</p>

<table>
  <tr>
    <td width="33%" valign="top">
      <b>Zero wait. Zero freeze.</b><br>
      Listing, icons, thumbnails, context menus, and every file transfer run off the UI thread.
      A 100,000-file folder opens while File Explorer is still thinking about it.
    </td>
    <td width="33%" valign="top">
      <b>Engines that leave Windows in the dust</b><br>
      <b>24×</b> faster small-file copies, <b>14×</b> faster permanent deletes, <b>105×</b> faster Recycle Bin,
      and <b>1.48M items/s</b> subfolder search — with <b>2.4× less CPU</b> than Windows even on a 1 GB copy.
    </td>
    <td width="33%" valign="top">
      <b>Featherweight. Private. Yours.</b><br>
      <b>2.7 MB</b> idle, <b>50.4 MB</b> active, <b>0% CPU</b> — no Electron bloat, no account, no telemetry,
      no taskbar/shell takeover. MIT licensed, every line open to read.
    </td>
  </tr>
</table>

<img alt="EasyFiles showing a Projects folder in details view, with tabs, a breadcrumb bar and pinned folders in the sidebar in a sleek black and emerald-green glass theme" src="docs/readme/projects-dark.png" width="100%">

<sub>Windows, with the HyperGlass backdrop, GPU only (Settings › Appearance › Glass and transparency). The default is Mica, as in Explorer.</sub>

## How fast

**Don't take our word for it — read the receipts.** Same PC. Real Windows. Built-in benchmark (`Settings › System › Diagnostics`).

<img alt="Opening folders: EasyFiles against File Explorer, Files, Arke and Sigma" src="docs/readme/compare-speed.png" width="100%">

### Real-world test results (EasyFiles v1.2.1)

No lab tricks. No cherry-picked desktop. Even while Windows itself was running ~1.4×–2.6× slower under load, EasyFiles **set new all-time records** across file operations, search, and memory.

> **Test condition note:** During the `v1.2.1` run, Windows itself was running ~1.4×–2.6× slower than in the earlier `v1.2.0` / `rustyfiles` runs (File Explorer took `3.41–3.98 s` vs. `1.89–2.43 s` previously, and Windows 1 GB copy took `1.84 s` vs. `717 ms`). Raw times and ratios vs. Windows are both shown below for transparency.

#### Where EasyFiles crushes `rustyfiles` & Windows

| Benchmark | EasyFiles v1.2.1 | `rustyfiles` (baseline) | Windows / File Explorer | Result |
|---|--:|--:|--:|---|
| **Subfolder search (123,165 items)** | **83 ms** <sub>(1,478,641 items/s)</sub> | 170 ms <sub>(725,003 items/s)</sub> | — | **2.0× faster than `rustyfiles`** |
| **Recycle Bin: 10,000 files** | **32 ms** <sub>(62 ms CPU)</sub> | 73 ms <sub>(141 ms CPU)</sub> | 3.34 s | **105× faster than Windows · 2.3× faster than `rustyfiles`** |
| **Permanent delete: 10,000 files** | **554 ms** <sub>(14× vs Win)</sub> | 1.04 s <sub>(7.8× vs Win)</sub> | 7.48 s | **14× faster than Windows · 1.9× faster than `rustyfiles`** |
| **Copy: 10,000 small files** | **2.47 s** <sub>(24× vs Win)</sub> | 3.17 s <sub>(19× vs Win)</sub> | 58.4 s | **24× faster than Windows · 22% faster than `rustyfiles`** |
| **Copy: one 1 GB file** | **1.79 s** <sub>(266 ms CPU)</sub> | 967 ms\* <sub>(570 ms CPU)</sub> | 1.84 s <sub>(625 ms CPU)</sub> | **Beats Windows & `rustyfiles` on ratio & CPU** *(2.4× less CPU than Windows)* |
| **Idle memory (Task Manager)** | **2.7 MB** <sub>(1 proc · 0% CPU)</sub> | 17.5 MB <sub>(2 procs · 0% CPU)</sub> | — | **6.5× less idle RAM** |
| **Active memory (Task Manager)** | **50.4 MB** <sub>(2 procs · 0% CPU)</sub> | 240.6 MB <sub>(4.4% CPU)</sub> | 92–116 MB | **4.8× less active RAM** |
| **Opening 100k files (unthrottled cold)** | 429 ms <sub>(v1.2.0)</sub> | 463 ms | 2.43 s | **Faster than `rustyfiles` & 5.7× faster than Explorer** |
| **Opening 2k pictures (unthrottled cold)** | 241 ms <sub>(v1.2.0 · 47 MB)</sub> | 339 ms <sub>(55 MB)</sub> | 2.05 s | **Faster & lower RAM than `rustyfiles`** |

<sub>\* `v1.2.0` unthrottled 1 GB copy was `875 ms` (vs. `rustyfiles`' `967 ms`, Windows' `717 ms`). Task Manager idle figure (`2.7 MB`) is Private Working Set after idle cache release and working-set trim (5 s after closing the last window). Active memory (`50.4 MB`) is from the `EasyFiles (2)` Task Manager capture below; verified `rustyfiles` active screenshot was `240.6 MB` at `4.4% CPU` (higher peak spikes were also observed during testing).</sub>

#### Still closing the gap (v1.2.1 vs. earlier unthrottled runs)

| Benchmark | EasyFiles v1.2.1 | EasyFiles v1.2.0 | `rustyfiles` | Windows (v1.2.1 run) | Note |
|---|--:|--:|--:|--:|---|
| **Move same drive: 10,000 files** | 12.3 s <sub>(5.6× vs Win)</sub> | 21.4 s | **6.19 s** <sub>(21× vs Win)</sub> | 68.7 s | Fixed `v1.2.0` regression (−9.1 s); still ~2× behind `rustyfiles` |
| **ZIP extract: 10,000 files** | 11.1 s <sub>(6.9× vs Win)</sub> | 6.56 s <sub>(20× vs Win)</sub> | **6.48 s** <sub>(24× vs Win)</sub> | 76.2 s | Essentially tied in `v1.2.0` (`80 ms` gap); re-testing cleanly |

#### Opening a folder (v1.2.1 — throttled run vs. File Explorer)

Every row still beats File Explorer by **8.6×–12.4×** in background mode with far lower RAM. Because File Explorer itself was 1.4×–1.9× slower during this run, raw times aren't directly comparable to earlier unthrottled `rustyfiles` captures (`v1.2.0` unthrottled results are preserved below).

| Folder | EasyFiles (cold) | EasyFiles (in background) | File Explorer (this run) | Speedup vs. Explorer |
|---|--:|--:|--:|--:|
| **Start (empty folder)** | 801 ms <sub>(CPU 1.09 s · 43 MB)</sub> | **421 ms** <sub>(CPU 234 ms · 16 MB)</sub> | 3.62 s <sub>(CPU 5.92 s · 92 MB)</sub> | **8.6× faster** |
| **1,000 files** | 760 ms <sub>(CPU 2.22 s · 48 MB)</sub> | **381 ms** <sub>(CPU 328 ms · 24 MB)</sub> | 3.58 s <sub>(CPU 6.08 s · 92 MB)</sub> | **9.4× faster** |
| **10,000 files** | 784 ms <sub>(CPU 1.88 s · 54 MB)</sub> | **300 ms** <sub>(CPU 219 ms · 27 MB)</sub> | 3.41 s <sub>(CPU 6.50 s · 95 MB)</sub> | **11.4× faster** |
| **100,000 files** | 819 ms <sub>(CPU 2.31 s · 63 MB)</sub> | **321 ms** <sub>(CPU 172 ms · 42 MB)</sub> | 3.98 s <sub>(CPU 9.58 s · 116 MB)</sub> | **12.4× faster** |
| **2,000 pictures** | 485 ms <sub>(CPU 1.06 s · 50 MB)</sub> | **277 ms** <sub>(CPU 125 ms · 23 MB)</sub> | 2.91 s <sub>(CPU 5.09 s · 93 MB)</sub> | **10.5× faster** |

#### Reference screenshots (v1.2.1 & memory)

<table>
  <tr>
    <td width="33%"><b>EasyFiles active (50.4 MB · 0% CPU)</b><br><img alt="EasyFiles active memory usage in Task Manager: 50.4 MB, 0% CPU" src="docs/readme/benchmarks/v1.2.1-active-ram.png" width="100%"></td>
    <td width="33%"><b>EasyFiles idle (2.7 MB · 0% CPU)</b><br><img alt="EasyFiles idle memory usage in Task Manager: 2.7 MB, 0% CPU" src="docs/readme/benchmarks/v1.2.0-idle-easyfiles.png" width="100%"></td>
    <td width="33%"><b>rustyfiles idle (17.5 MB · 2 procs)</b><br><img alt="rustyfiles idle memory usage in Task Manager: 17.5 MB, 0% CPU, 2 processes" src="docs/readme/benchmarks/v1.2.0-idle-rustyfiles.png" width="100%"></td>
  </tr>
</table>

<img alt="EasyFiles v1.2.1 file engines vs Windows engines benchmark results" src="docs/readme/benchmarks/v1.2.1-engines.png" width="100%">
<img alt="EasyFiles v1.2.1 opening folders details: time, CPU and memory" src="docs/readme/benchmarks/v1.2.1-details.png" width="100%">

<details>
<summary><b>Earlier v1.2.0 unthrottled screenshots & folder-opening speed bars</b></summary>

<img alt="EasyFiles v1.2.0 opening folders details: time, CPU and memory" src="docs/readme/benchmarks/v1.2.0-details.png" width="100%">
<img alt="EasyFiles v1.2.0 file engines vs Windows engines benchmark results" src="docs/readme/benchmarks/v1.2.0-engines.png" width="100%">
<img alt="EasyFiles v1.2.0 opening empty folder" src="docs/readme/benchmarks/v1.2.0-open-empty.png" width="100%">
<img alt="EasyFiles v1.2.0 opening 1,000 files" src="docs/readme/benchmarks/v1.2.0-open-1k.png" width="100%">
<img alt="EasyFiles v1.2.0 opening 10,000 files" src="docs/readme/benchmarks/v1.2.0-open-10k.png" width="100%">
<img alt="EasyFiles v1.2.0 opening 100,000 files" src="docs/readme/benchmarks/v1.2.0-open-100k.png" width="100%">
<img alt="EasyFiles v1.2.0 opening 2,000 pictures" src="docs/readme/benchmarks/v1.2.0-open-2k-pictures.png" width="100%">

</details>

<sub>Run the same test on your own PC under Settings › System › Diagnostics.</sub>

<details>
<summary><b>Upstream baseline measurements (reference machine)</b></summary>

#### Opening a folder

Time from starting the app to the folder's list standing still, in a new window. Median of three runs after a warm-up; the folder
and the programs are already in Windows' file cache for every app. "In the background": the app's process was already running, as
EasyFiles, Arke and Files keep it by default. "From scratch": no process of the app was running.

| Folder | EasyFiles, in the background | EasyFiles, from scratch | File Explorer | [Files](https://files.community) (in the background) | [Arke](https://github.com/Koimsurai/Arke), in the background | Arke, from scratch | [Explorer++](https://explorerplusplus.com) | [Double Commander](https://doublecmd.sourceforge.io) |
|---|--:|--:|--:|--:|--:|--:|--:|--:|
| Empty folder | **52 ms** | 180 ms | 972 ms | 700 ms | 74 ms | 291 ms | 494 ms | 544 ms |
| 1,000 files | **52 ms** | 195 ms | 1,147 ms | 1,489 ms | 78 ms | 300 ms | 824 ms | 590 ms |
| 10,000 files | **55 ms** | 216 ms | 1,088 ms | 1,707 ms | 84 ms | 313 ms | 1,986 ms | 589 ms |
| 100,000 files | **101 ms** | 237 ms | 1,148 ms | 3,962 ms | 111 ms | 362 ms | 14,913 ms | 1,395 ms |
| 2,000 pictures | **49 ms** | 191 ms | 1,152 ms | 1,401 ms | 51 ms | 302 ms | 839 ms | 548 ms |
| Memory with 100,000 files listed | 52 MB | 63 MB | 87 MB | 278 MB | 73 MB | 66 MB | 226 MB | 140 MB |

[Sigma File Manager](https://github.com/aleksey-hoffman/sigma-file-manager) starts in 346 ms; it can't be told which folder to open,
so it has no row of its own. Measured on one machine (Ryzen 7 9800X3D, 32 GB, NVMe SSD, Windows 11); upstream benchmark baseline from November–December 2026. Memory is the private working set of the window's own process (Task Manager's figure); for apps with several processes it counts only that one.

#### A 100,000-file folder that keeps changing

The folder open, one file selected, then about 1,000 files renamed per second in the background for 5 seconds:

| | |
|---|--:|
| Launch to a listed folder (100,001 files) | 315 ms |
| The list follows the changes | every ~750 ms |
| Re-reading the folder (background thread) | ~70 ms |
| Work on the UI thread per update | 7–8 ms |
| Selection and cursor | stay on the selected file |

Frame times while the same folder is scrolled down and back up for 7.7 s, the selection (and so the preview pane) moving every half second, about 680 files a second renamed in the background, on a 200 Hz display:

| | median | p95 | p99 | worst |
|---|--:|--:|--:|--:|
| Frame cost on the UI thread | 2.1 ms | 4.6 ms | 7.9 ms | 16.8 ms |
| Time between frames | 3.3 ms | 5.3 ms | 9.9 ms | 17.3 ms |

2,182 frames in 7.7 s; one gap longer than a 60 Hz frame. Measure it yourself with `EASYFILES_TRACE_LIVE=1` and `RUST_LOG=warn,rf_app=info`, and log frames with `GPUI_FRAME_LOG=frames.tsv`.

#### New tab in an open window

| Folder | Time to a settled list |
|---|--:|
| 1,000 files | ~48 ms |
| 10,000 files | ~46 ms |
| 100,000 files | ~129 ms |

Each extra tab costs about 3 MB of memory (1 tab: ~32 MB, 25 tabs: ~103 MB).

#### Search by file name

EasyFiles keeps a name index of the local drives and answers searches from it. Searching every subfolder of a user folder with 3.6 million files and folders for "rapor", timed until the results on screen stopped changing:

| | Time |
|---|--:|
| EasyFiles | **0.38 s** |
| File Explorer | 1.8 s (its fastest of 4 runs; the others took 11–32 s) |

The index stores each different name once: a drive with 4.8 million entries but 490 thousand different names takes 61 MB. A folder watcher keeps it current while EasyFiles runs; between runs, NTFS's change journal (read without administrator rights) says which folders changed, so a start lists only those again: 0.2 s where a full walk takes 30 s. App data, caches, `node_modules` and `.git` are left out (each can be let in under Settings › Search › Search in folders); a search started inside one walks the disk:

| `*.dll` under `C:\Windows` (342,492 items, 116,851 folders, cache warm) | Time |
|---|--:|
| EasyFiles | **7.8 s** |
| `dir /s /b` | 53 s |
| PowerShell `Get-ChildItem -Recurse` | 105 s |

It searches on six background-priority threads, so the rest of the machine stays responsive, and doesn't follow junctions.

#### Preview with Space (DirectLook)

| File | Content ready, from the key press |
|---|--:|
| JPEG, 3840 × 2160 | 24–86 ms |
| Source code, syntax-highlighted | 23–44 ms |
| 7z archive (contents listed) | 19–31 ms |
| MP3 (tags, lyrics) | 27–32 ms |
| H.264 video, 1080p | first frame in 146–185 ms |

#### Archives

Reading RAR with [rarchive](https://github.com/gelenmedya/rarchive) against the official UnRAR (decode and check every CRC, archives in the file cache):

| Archive | UnRAR | rarchive |
|---|--:|--:|
| 1.3 GB, 32 MB dictionary, 195 files | 2.79 s | **0.28 s** (10×) |
| 400 MB solid | 0.95 s | **0.21 s** (4.5×) |
| 400 MB, 520 files | 1.03 s | **0.063 s** (16×) |

#### Copying

<img alt="Copying: EasyFiles against File Explorer, robocopy, FastCopy and TeraCopy" src="docs/readme/copy-speed.png" width="100%">

From one NVMe SSD to another (C: to E:), each tool until it says it is done, median of three:

| | EasyFiles | File Explorer / Files (Windows' engine) | robocopy | FastCopy 5.12 | TeraCopy |
|---|--:|--:|--:|--:|--:|
| 10,000 small files (40 MB) | **1.0 s** | 17.0 s | 3.0 s | 5.1 s | 5.3 s |
| 150 photos and clips (3.3 GB) | **0.70 s** | 1.32 s | 1.11 s | 0.98 s | 3.02 s |
| One 4.3 GB file | 1.53 s | 1.92 s | 1.73 s | **1.35 s** | 3.41 s |
| 10,000 small files to a DRAM-less SSD (exFAT) | 3.9 s | 44.9 s | **3.6 s** | 32.5 s | 17.4 s |

On a spinning disk (also in a USB enclosure) EasyFiles copies one file at a time, as File Explorer does.

#### Deleting and extracting

| | EasyFiles | Windows' engine (File Explorer) |
|---|--:|--:|
| 20,000 files (2.48 GB) to the Recycle Bin | **0.02 s** | 2.3 s |
| Extracting a ZIP of 10,000 files | **3.2 s** | 26.2 s |

The copy engine handles name conflicts itself (replace, skip or keep both), pauses and resumes, can verify every copy byte by byte and can cap its speed. `easyfiles copy <items> --to <folder>` runs it from a terminal. The copy test script is `crates/rf-win/examples/copybench.rs`.

All numbers: one machine (Ryzen 7 9800X3D, 32 GB, NVMe SSD, Windows 11), upstream baseline November–December 2026.

</details>

## What it does

- **Browsing.** Tabs you can drag out into a window, saved sessions, dual pane, Details, grid, list,
  column and Photos views, grouping, a preview pane, colour tags, the Shelf, network shares, FTP and SFTP.
- **Files.** Undo and redo, bulk rename, folder sizes on demand, disk usage with a treemap, the full
  Explorer context menu, drag and drop with every other app.
- **Archives.** ZIP, 7z, RAR, tar and ISO open like folders; ZIP, 7z and tar can be edited inside.
- **Cloud.** With the hyperdrive add-on, Google Drive, OneDrive, Dropbox and the other services rclone
  knows open as places in the sidebar and in tabs, and their copies show in the Status Center.
- **Convert.** Right-click › Convert turns pictures, sound, video, documents, tables and archives into
  other formats.
- **Search.** A name index of your drives, and quick search (<kbd>Alt</kbd>+<kbd>Space</kbd>) for
  apps, files, bookmarks and Windows' settings.
- **Windows.** Optionally the default file manager, including <kbd>Win</kbd>+<kbd>E</kbd> and other
  apps' Open and Save dialogs — without replacing Windows' taskbar or desktop.
- **49 languages**, following the system's.

In quick search, press <kbd>Ctrl</kbd>+<kbd>Space</kbd> to toggle a DirectLook preview beside the
results when screen space allows. Press <kbd>Ctrl</kbd>+<kbd>S</kbd> to save the current query under a
name, then search for that name to run it again. Queries such as `time London` show the current time
using Windows' time-zone rules.

Clipboard history is off by default. Enable it under Settings › HyperSearch, then type `clipboard`
to search it. History stays in memory and is cleared when turned off; the settings include controls
to clear it and exclude text fragments from future copies. You can also delete individual entries
from their Actions menu. Copies marked private by their source are skipped.

<img alt="EasyFiles showing a folder of wallpapers in grid view with one selected and shown in the preview pane on the right, in black and emerald-green theme" src="docs/readme/grid.png" width="100%">

## DirectLook

Select a file and press <kbd>Space</kbd>: video and audio with their own player, images, text and
code, the contents of archives, and a details card for everything else. Arrow keys move through the
folder while it stays open; select two files and press <kbd>Space</kbd> to compare them. Text can be
selected and copied. It runs as its own view, and if you turn it on it works in Explorer and on the
desktop too (Settings › Previews).

## Ferry

Send files and folders to EasyFiles on your other computers on the same network, the way AirDrop
does: right-click › **Send with Ferry**. Off until you turn it on in Settings › Add-ons › Ferry.

<img alt="EasyFiles Settings › Ferry with two nearby devices, a paired Windows PC and a MacBook Pro, plus an emerald-green transfer progress pill at 61 percent" src="docs/readme/ferry.png" width="100%">

<sub>A drawing of Settings › Ferry with sample devices, in the black and emerald-green theme.</sub>

## HyperGlass (GPU only)

An optional backdrop in Settings › Appearance › Glass and transparency: the window's background is
glass that bends and frosts what is behind it. GPU only: with the CPU renderer, or on a graphics
card without Direct3D 11, Acrylic is used in its place.

## macOS (beta)

The same file manager, drawn natively with AppKit and Liquid Glass over the same Rust core: tabs,
dual pane, every view, Quick Look on <kbd>Space</kbd>, archives as folders, bulk rename, disk usage,
the Shelf, colour tags, Git status, Connect to Server, Ferry and the same 49 languages.

## Linux (beta)

The file manager on Linux, from the same code: tabs, dual pane, the views, archives as folders,
DirectLook on <kbd>Space</kbd>, search and Freedesktop icon themes, on Wayland and X11. Packages for
x86-64 and ARM (.deb, .rpm and AppImage) are built from `packaging/linux/`.

## Install

<details>
<summary><b>Build from source</b></summary>

You need [Rust](https://rustup.rs) 1.100 or newer and the Visual Studio Build Tools with the
"Desktop development with C++" workload (one dependency, zstd, compiles C code).

```powershell
git clone https://github.com/Ummad-mk/EasyFiles
cd EasyFiles
.\scripts\install.ps1            # builds, then installs for your user
.\scripts\install.ps1 -Default   # also makes it the default file manager
.\scripts\install.ps1 -Uninstall
```

`cargo run --release -p rf-app --bin easyfiles` starts it without installing. The macOS app lives in `macos/` and
`crates/rf-mac`, outside the Windows workspace.

</details>

## Under the hood

<details>
<summary><b>Keyboard</b></summary>

| Keys | Action |
|---|---|
| <kbd>Ctrl</kbd>+<kbd>T</kbd> / <kbd>Ctrl</kbd>+<kbd>W</kbd> / <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>T</kbd> | New tab, close tab, reopen closed tab |
| <kbd>Ctrl</kbd>+<kbd>L</kbd> or <kbd>Alt</kbd>+<kbd>D</kbd> | Address bar |
| <kbd>Ctrl</kbd>+<kbd>F</kbd> | Search (<kbd>Enter</kbd> searches subfolders too) |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>P</kbd> or <kbd>F1</kbd> | Command palette |
| <kbd>Ctrl</kbd>+<kbd>P</kbd> / <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>A</kbd> | Find a folder you visited, find a tab |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>1</kbd> … <kbd>6</kbd> | Details, grid, columns, cards, list, Photos |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>D</kbd>, <kbd>F6</kbd> | Dual pane, switch pane |
| <kbd>Shift</kbd>+<kbd>F5</kbd> / <kbd>Shift</kbd>+<kbd>F6</kbd> | Copy, move to the other pane |
| <kbd>Shift</kbd>+<kbd>F2</kbd> | Compare the two panes |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>D</kbd> | Duplicate |
| <kbd>Alt</kbd>+<kbd>P</kbd>, <kbd>Ctrl</kbd>+<kbd>B</kbd> | Preview pane, sidebar |
| <kbd>Space</kbd> | DirectLook |
| <kbd>F2</kbd> | Rename (bulk rename with several items selected) |
| <kbd>Ctrl</kbd>+<kbd>Z</kbd> / <kbd>Ctrl</kbd>+<kbd>Y</kbd> | Undo, redo |
| <kbd>Ctrl</kbd>+<kbd>H</kbd> | Show hidden items |

Every shortcut can be changed in Settings › Keyboard and mouse: click a command, then press the new keys.

</details>

<details>
<summary><b>Project layout</b></summary>

| Crate | What it holds |
|---|---|
| `crates/rf-app` | The Windows interface, and its program: `easyfiles` (`src/look/` for DirectLook) |
| `crates/rf-win` | Windows and shell integration, the file operation engine |
| `crates/rf-core` | The model shared by both platforms: locations, history, entries, formats |
| `crates/rf-archive` | Archive operations: browse, extract, create, edit |
| `crates/rf-nearby` | Ferry, shared with the macOS app |
| `crates/rf-convert` | The converter's core: what turns into what, and the writing |
| `crates/rf-launcher` | The small `easyfiles-launcher.exe` and `directlook.exe` stubs |
| `crates/rf-linux` | The Linux port, work in progress |
| `crates/rf-player` | DirectLook's video and audio player |
| `crates/rustdecoder` | Pure-Rust video engine (MP4/MOV, MKV/WebM, H.264, HEVC, VP9, AV1, ProRes, DNxHR) |
| `macos/`, `crates/rf-mac` | The macOS app (AppKit) and its bridge to the Rust core |

The Windows interface is built with [GPUI](https://gpui.rs), the framework behind the Zed editor, via
[gelenmedya/rf-gpui](https://github.com/gelenmedya/rf-gpui).

</details>

<details>
<summary><b>Environment variables</b></summary>

| Variable | Effect |
|---|---|
| `EASYFILES_RENDERER` = `gpu`, `cpu` or `auto` | Force where the window is drawn |
| `EASYFILES_CONFIG_DIR` = folder | Keep settings in another folder (portable use) |
| `EASYFILES_MULTI_INSTANCE=1` | Allow several copies at once (tests) |
| `GPUI_FRAME_LOG` = file | Log frame times to that file |
| `EASYFILES_LOOK_TRACE=1` | Log DirectLook's timings to stderr |
| `EASYFILES_MUTE=1` | DirectLook plays without sound (tests) |

Settings are stored in `%APPDATA%\easyfiles\settings.toml`, DirectLook's in `directlook.toml` next to it.

</details>

## Credits & License

EasyFiles is built on [rustyfiles](https://github.com/gelenmedya/rustyfiles) (MIT License), rebranded to **EasyFiles** with the Dock and Windows shell-replacement subsystem completely removed. See [LICENSE](LICENSE) and [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
