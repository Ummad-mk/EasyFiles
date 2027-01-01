<img alt="EasyFiles: a file manager for Windows and macOS that never freezes. Written in Rust. Drawn as an EasyFiles window on a folder of 100,000 files, opened in 105 ms" src="docs/readme/cover.png" width="100%">

<p align="center">
  <b>Built to humiliate File Explorer. Proven in real benchmarks.</b><br>
  Instant tabs, dual panes, archives that open like folders, and <kbd>Space</kbd> previews in milliseconds.<br>
  Pure Rust. <b>2.7 MB idle.</b> <b>50.4 MB active.</b> <b>0% CPU.</b> Windows, macOS (beta), and Linux (beta).
</p>

<table align="center">
  <tr>
    <td align="center" width="25%"><h3>4.50M/s</h3>subfolder search speed<br><sub>123,145 items in 27 ms · <b>4.5× less CPU than rustyfiles</b></sub></td>
    <td align="center" width="25%"><h3>11 ms</h3>10,000 files to Recycle Bin<br><sub><b>103× faster than Windows</b> · 2.4× faster than rustyfiles</sub></td>
    <td align="center" width="25%"><h3>46 ms</h3>empty folder open (BG)<br><sub><b>23.3× faster than Explorer</b> · 5/5 cold opens beat rustyfiles</sub></td>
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
      <b>103×</b> faster Recycle Bin (11 ms), <b>19×</b> faster 10k moves (1.94 s, 14.6× less RAM), <b>16×</b> faster ZIP extraction,
      and <b>4.50M items/s</b> subfolder search (27 ms) — with <b>4.5× less CPU</b> than <code>rustyfiles</code>.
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

### Head-to-head: EasyFiles v1.2.1 vs. `rustyfiles` vs. Windows (Best Performance)

Same PC, plugged in, Windows **Best Performance** mode, run back-to-back with the built-in benchmark (`Settings › System › Diagnostics`).

**Summary:** EasyFiles wins **5 / 5 cold folder opens**, **3 / 5 background opens** (1 exact tie, 1 trailed by `6 ms` while using `2.4×` less RAM), **beats or ties `rustyfiles` on 6 / 7 engine wall times** (and beats it against Windows' baseline on **all 7 / 7**), uses **`4.5×` less CPU on Search**, **`4.7×` less CPU on 1 GB copy**, **`6.5×` less idle RAM**, and **`4.8×` less active RAM**.

#### Opening a folder (time, CPU and memory)

| Folder | EasyFiles v1.2.1 | `rustyfiles` | File Explorer | RAM (Easy / Rusty / Win) | Winner |
|---|--:|--:|--:|--:|---|
| **Empty (cold)** | **116 ms** <sub>(125 ms CPU)</sub> | 128 ms <sub>(94 ms CPU)</sub> | 1.07 s | **39 MB** / 40 MB / 97 MB | **EasyFiles** *(9.2× vs Explorer)* |
| **Empty (BG)** | **46 ms** <sub>(62 ms CPU)</sub> | 54 ms <sub>(16 ms CPU)</sub> | 1.07 s | **20 MB** / 49 MB / 97 MB | **EasyFiles** *(23.3× vs Explorer · 2.5× less RAM)* |
| **1,000 files (cold)** | **178 ms** <sub>(484 ms CPU)</sub> | 220 ms <sub>(359 ms CPU)</sub> | 1.14 s | **48 MB** / 49 MB / 96 MB | **EasyFiles** *(6.4× vs Explorer)* |
| **1,000 files (BG)** | 50 ms <sub>(78 ms CPU)</sub> | **44 ms** <sub>(62 ms CPU)</sub> | 1.14 s | **24 MB** / 58 MB / 96 MB | `rustyfiles` *(−6 ms)* · **EasyFiles `2.4×` less RAM** |
| **10,000 files (cold)** | **206 ms** <sub>(406 ms CPU)</sub> | 216 ms <sub>(547 ms CPU)</sub> | 1.12 s | **51 MB** / 52 MB / 99 MB | **EasyFiles** *(−10 ms · −141 ms CPU)* |
| **10,000 files (BG)** | **48 ms** <sub>(62 ms CPU)</sub> | 54 ms <sub>(47 ms CPU)</sub> | 1.12 s | 27 MB / 27 MB / 99 MB | **EasyFiles** *(23.3× vs Explorer)* |
| **100,000 files (cold)** | **183 ms** <sub>(531 ms CPU)</sub> | 218 ms <sub>(734 ms CPU)</sub> | 1.27 s | **66 MB** / 69 MB / 120 MB | **EasyFiles** *(−35 ms · −203 ms CPU)* |
| **100,000 files (BG)** | 109 ms <sub>(141 ms CPU)</sub> | 109 ms <sub>(125 ms CPU)</sub> | 1.27 s | 48 MB / 48 MB / 120 MB | **Exact tie** *(11.7× vs Explorer)* |
| **2,000 pictures (cold)** | **141 ms** <sub>(203 ms CPU)</sub> | 147 ms <sub>(234 ms CPU)</sub> | 1.10 s | 50 MB / **47 MB** / 97 MB | **EasyFiles** *(−6 ms · −31 ms CPU)* |
| **2,000 pictures (BG)** | **106 ms** <sub>(47 ms CPU)</sub> | 119 ms <sub>(47 ms CPU)</sub> | 1.10 s | 28 MB / **27 MB** / 97 MB | **EasyFiles** *(10.4× vs Explorer)* |

<sub>File Explorer times are from the EasyFiles run (Explorer closed by itself during `rustyfiles`' run).</sub>

#### File engines (vs. Windows' engine)

| Engine | EasyFiles v1.2.1 | `rustyfiles` | Windows (Easy / Rusty run) | CPU (Easy / Rusty) | Winner |
|---|--:|--:|--:|--:|---|
| **Copy: 10,000 small files** | **1.47 s** <sub>(9.9× · +10 MB)</sub> | 1.49 s <sub>(9.8× · +10 MB)</sub> | 14.5 s / 14.6 s | **4.95 s** / 5.33 s | **EasyFiles** *(−20 ms · −380 ms CPU)* |
| **Copy: one 1 GB file** | 654 ms <sub>(same vs Win · +16 MB)</sub>\* | 393 ms <sub>(1.3× slower vs Win · +0 MB)</sub>\* | 647 ms / 309 ms | **55 ms** / 258 ms | **EasyFiles on ratio & CPU** *(4.7× less CPU)* |
| **Extract ZIP: 10,000 files** | **1.97 s** <sub>(16× · +16 MB)</sub> | 1.97 s <sub>(15× · +16 MB)</sub> | 30.6 s / 29.6 s | **3.30 s** / 3.44 s | **Tie wall time · EasyFiles wins CPU & ratio** |
| **Recycle Bin: 10,000 files** | **11 ms** <sub>(103× · +0 MB)</sub> | 26 ms <sub>(46× · +0 MB)</sub> | 1.17 s / 1.17 s | **23 ms** / 55 ms | **EasyFiles** *(2.4× faster · 2.4× less CPU)* |
| **Permanent delete: 10,000 files** | **306 ms** <sub>(10× · +2 MB)</sub> | 366 ms <sub>(8.3× · +1 MB)</sub> | 3.10 s / 3.04 s | 1.11 s / **844 ms** | **EasyFiles** *(−60 ms · 10× vs 8.3×)* |
| **Move same drive: 10,000 files** | **1.94 s** <sub>(19× · +17 MB)</sub> | 2.01 s <sub>(28× · +15 MB)</sub> | 36.7 s / 56.4 s | **1.97 s** / 2.05 s | **EasyFiles** *(−70 ms · −80 ms CPU · 14.6× less RAM than Win's +248 MB)* |
| **Search in subfolders (123k)** | **27 ms** <sub>(4,499,219/s · +1 MB)</sub> | 27 ms <sub>(4,491,373/s · +1 MB)</sub> | — | **31 ms** / 141 ms | **EasyFiles** *(4.5× less CPU · higher items/s)* |

<sub>\* On Copy 1 GB, Windows itself ran **2.1× faster** during `rustyfiles`' capture (`309 ms` vs. `647 ms`) due to NVMe/cache state; relative to Windows, EasyFiles matched it (`654 ms` vs. `647 ms`) with **4.7× less CPU**, while `rustyfiles` ran `1.3×` slower than Windows (`393 ms` vs. `309 ms`).</sub>

#### Memory usage (Task Manager)

| Metric | EasyFiles | `rustyfiles` | Result |
|---|--:|--:|---|
| **Idle memory (tray)** | **2.7 MB** <sub>(1 proc · 0% CPU)</sub> | 17.5 MB <sub>(2 procs · 0% CPU)</sub> | **6.5× less idle RAM** |
| **Active memory (Task Manager)** | **50.4 MB** <sub>(2 procs · 0% CPU)</sub> | 240.6 MB <sub>(4.4% CPU)</sub> | **4.8× less active RAM** |

<sub>Task Manager idle figure (`2.7 MB`) is Private Working Set after idle cache release and working-set trim (5 s after closing the last window). Active memory (`50.4 MB`) is from the `EasyFiles (2)` capture below; verified `rustyfiles` active screenshot was `240.6 MB` at `4.4% CPU`.</sub>

#### Best Performance head-to-head screenshots

<table>
  <tr>
    <td width="50%"><b>EasyFiles v1.2.1 — Opening folders</b><br><img alt="EasyFiles v1.2.1 Best Performance opening folders details: time, CPU and memory" src="docs/readme/benchmarks/v1.2.1-bestperf-easyfiles-details.png" width="100%"></td>
    <td width="50%"><b>rustyfiles — Opening folders</b><br><img alt="rustyfiles Best Performance opening folders details: time, CPU and memory" src="docs/readme/benchmarks/v1.2.1-bestperf-rustyfiles-details.jpg" width="100%"></td>
  </tr>
  <tr>
    <td width="50%"><b>EasyFiles v1.2.1 — Engines vs. Windows</b><br><img alt="EasyFiles v1.2.1 Best Performance file engines vs Windows" src="docs/readme/benchmarks/v1.2.1-bestperf-easyfiles-engines.png" width="100%"></td>
    <td width="50%"><b>rustyfiles — Engines vs. Windows</b><br><img alt="rustyfiles Best Performance file engines vs Windows" src="docs/readme/benchmarks/v1.2.1-bestperf-rustyfiles-engines.jpg" width="100%"></td>
  </tr>
</table>

#### Memory screenshots (Task Manager)

<table>
  <tr>
    <td width="33%"><b>EasyFiles active (50.4 MB · 0% CPU)</b><br><img alt="EasyFiles active memory usage in Task Manager: 50.4 MB, 0% CPU" src="docs/readme/benchmarks/v1.2.1-active-ram.png" width="100%"></td>
    <td width="33%"><b>EasyFiles idle (2.7 MB · 0% CPU)</b><br><img alt="EasyFiles idle memory usage in Task Manager: 2.7 MB, 0% CPU" src="docs/readme/benchmarks/v1.2.0-idle-easyfiles.png" width="100%"></td>
    <td width="33%"><b>rustyfiles idle (17.5 MB · 2 procs)</b><br><img alt="rustyfiles idle memory usage in Task Manager: 17.5 MB, 0% CPU, 2 processes" src="docs/readme/benchmarks/v1.2.0-idle-rustyfiles.png" width="100%"></td>
  </tr>
</table>

<details>
<summary><b>Earlier v1.2.1 throttled-mode run</b></summary>

During the earlier `v1.2.1` run, Windows itself was running ~1.4×–2.6× slower under load (`Explorer 3.41–3.98 s`, `Win Copy 10k 58.4 s`, `Win Copy 1 GB 1.84 s`).

<img alt="EasyFiles v1.2.1 file engines vs Windows engines benchmark results" src="docs/readme/benchmarks/v1.2.1-engines.png" width="100%">
<img alt="EasyFiles v1.2.1 opening folders details: time, CPU and memory" src="docs/readme/benchmarks/v1.2.1-details.png" width="100%">

</details>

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

## Optional tools & ATON Search

Every tool below is **off by default** and does zero background work until you turn it on. You can
launch or enable them directly from **Home › New tools** or from **Settings › System › Performance › Optional tools**.

### ATON Search (`Alt`+`Space`)

The quick-search overlay uses a two-pane layout with a live side preview:

- **Filter tabs:** switch between `All`, `Files`, `Apps`, `Web`, and `Recent` with live result counts.
- **Side preview pane:** shows file size, bounded folder item counts, relative modified time, parent folder, a one-click **Copy path / Copy link** box, and action pills (`Enter Open`, `Ctrl+Enter Show in folder`, `Ctrl+Space Preview`, and `Ctrl+Shift+Enter Run as administrator` for apps).
- **Actions menu:** click **`Ctrl + K`** (or right-click any row) to open the full actions menu.
- **Compact bar mode:** still available under Settings › ATON Search.
- **Full-text content indexing (optional):** enable **File content search index** in Optional tools to index supported text and code files in the background using Tantivy without affecting filename search. Turn on **ATON search engine (experimental)** alongside it to use the pure-Rust ATON engine (stored separately in `content_aton/`; shows a **Powered by ATON** badge in the search footer). Excluded folders and `*.easyvault` paths are never indexed or returned.

### Flow rules & preview mode

Automatically sort incoming files (for example, organizing Downloads into folders by type or date) and test rules safely before moving anything:

- **Where to set up rules:** click **Rules** on **Home › New tools**, on **Settings › System › Performance › Optional tools › Flow preview mode**, or open **Settings › Organizer**.
- **How to create a rule:** click **New rule** (or **Try example rule** when empty), pick a watched folder (e.g. `Downloads`), choose what matches (e.g. images or PDFs), and choose the destination template (e.g. `Pictures\{year}\{month}`).
- **How to test without touching files:** turn on **Flow preview mode**, click **Test** (from Optional tools, Organizer, or Home), and enter or click a sample filename such as `FA24-BSE-094 OS A1.pdf`, `Invoice_2027-01.pdf`, or `vacation_photo.jpg`. The tester shows which rule matches first and the simulated destination path without moving a single file.
- **Undo:** every Organizer run can be undone from the Status Center.

### Collections

Virtual groups that collect matching files **without copying or moving them**:

- Open **Collections** from Home or Optional tools (after enabling it).
- Create a **manual** collection (empty query) or a **smart** collection using search syntax such as `ext:pdf`, `ext:rs,md,toml`, or `ext:zip,exe,msi`.
- Click the built-in examples (**Recent PDFs**, **Modified Git files**, **Received downloads**) to try one immediately, and click **Export** to copy your collections as JSON.

### Workspaces

Save project links, split-pane ratios, and layout preferences together:

- Open **Workspaces** from Home or Optional tools.
- Click one of the starter templates (**University**, **Development**, or **Photography**) or type a custom name and click **Save**.
- Export your workspace definitions as JSON with **Export**. Files written by a newer schema version open safely as read-only.

### Operation history log

A recovery journal for completed file moves, copies, batch renames, and recycles:

- Turn on **Operation history log** in Optional tools, then click **Open** (also accessible from the Status Center).
- Filter by `All`, `Move`, `Copy`, `Rename batch`, `Recycle`, or `Needs review`.
- Expand any operation to inspect exact before/after paths (including collision-renamed targets such as `Report.pdf → Archive\Report (2).pdf`) and click **Copy summary** for a redacted JSON summary.

### File integrity check

Read-only verification for SHA-256 manifests, archives, and Windows shortcuts:

- **SHA-256 manifest:** enter a folder (e.g. `C:\Backups\Photos`) and manifest file (e.g. `C:\Backups\Photos\SHA256SUMS`), then click **Verify**.
- **Archive integrity:** enter a `.zip` / `.7z` path (e.g. `D:\Downloads\archive.zip`) in the first box and click **Check archive** to detect corruption within bounded limits.
- **Shortcut check:** enter a `.lnk` path (e.g. `C:\Users\Public\Desktop\App.lnk`) in the first box and click **Check shortcut** to verify its target exists.
- The empty state includes clickable example cards that fill sample paths in one click. Files inside scanned roots are never modified.

### Folder sync

Preview differences between two folders safely and run bounded one-way copies:

- Enter a left folder (e.g. `C:\Work\Docs`) and right folder (e.g. `D:\Backup\Docs`). Identical and nested folders are rejected automatically.
- Click **Preview** to inspect missing or changed files without writing anything.
- Click **Run one-way** to stage and copy changes from left to right using a deterministic base checkpoint.

### Archive preview

Enable **Archive preview** in Optional tools to review included and excluded files (with per-file overrides) before creating an archive from the context menu.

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
