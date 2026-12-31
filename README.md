<img alt="EasyFiles: a file manager for Windows and macOS that never freezes. Written in Rust. Drawn as an EasyFiles window on a folder of 100,000 files, opened in 105 ms" src="docs/readme/cover.png" width="100%">

<p align="center">
  <b>A file manager that never waits on the disk.</b><br>
  Tabs, dual panes, archives that open like folders and a preview on <kbd>Space</kbd>.<br>
  Written from scratch in Rust, for Windows, macOS (beta) and Linux (beta).
</p>

<table align="center">
  <tr>
    <td align="center" width="25%"><h3>35 ms</h3>Recycle Bin (10,000 files)<br><sub>Windows: 4.99 s (141× faster)</sub></td>
    <td align="center" width="25%"><h3>23×</h3>faster copying of 10,000 small files<br><sub>2.92 s, Windows: 66.9 s</sub></td>
    <td align="center" width="25%"><h3>13×</h3>faster permanent delete (10,000 files)<br><sub>706 ms, Windows: 8.97 s</sub></td>
    <td align="center" width="25%"><h3>768k/s</h3>subfolder search throughput<br><sub>123,165 items in 160 ms</sub></td>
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
      <b>Never waits on the disk</b><br>
      Listing, icons, thumbnails, the context menu and every copy run off the window's thread.
      A slow network share or a folder of 100,000 files can't freeze it.
    </td>
    <td width="33%" valign="top">
      <b>Explorer's work, done faster</b><br>
      Tabs, dual panes, archives as folders, a name index for instant search, bulk rename, undo,
      and its own copy engine: 17 times faster than File Explorer on small files.
    </td>
    <td width="33%" valign="top">
      <b>Free and yours</b><br>
      No account, no ads, nothing sent anywhere. MIT licensed, every line here to read.
      Clean, focused file manager without any shell or taskbar replacement bloat.
    </td>
  </tr>
</table>

<img alt="EasyFiles showing a Projects folder in details view, with tabs, a breadcrumb bar and pinned folders in the sidebar in a sleek black and emerald-green glass theme" src="docs/readme/projects-dark.png" width="100%">

<sub>Windows, with the HyperGlass backdrop, GPU only (Settings › Appearance › Glass and transparency). The default is Mica, as in Explorer.</sub>

## How fast

<img alt="Opening folders: EasyFiles against File Explorer, Files, Arke and Sigma" src="docs/readme/compare-speed.png" width="100%">

### Real-world test results (EasyFiles v1.2.0)

Measured directly with the built-in speed test (`Settings › System › Diagnostics`) on a real Windows PC:

#### Opening a folder (time, CPU and memory)

| Folder | EasyFiles (cold) | EasyFiles (in background) | File Explorer |
|---|--:|--:|--:|
| **Start (empty folder)** | 294 ms <sub>(CPU 906 ms · 46 MB)</sub> | **145 ms** <sub>(CPU 125 ms · 47 MB)</sub> | — <sub>(closed by itself)</sub> |
| **1,000 files** | 356 ms <sub>(CPU 1.09 s · 54 MB)</sub> | **135 ms** <sub>(CPU 109 ms · 25 MB)</sub> | — <sub>(closed by itself)</sub> |
| **10,000 files** | 397 ms <sub>(CPU 891 ms · 58 MB)</sub> | **150 ms** <sub>(CPU 156 ms · 30 MB)</sub> | — <sub>(closed by itself)</sub> |
| **100,000 files** | 429 ms <sub>(CPU 1.22 s · 81 MB)</sub> | **221 ms** <sub>(CPU 375 ms · 35 MB)</sub> | — <sub>(closed by itself)</sub> |
| **2,000 pictures** | 241 ms <sub>(CPU 422 ms · 47 MB)</sub> | **169 ms** <sub>(CPU 109 ms · 24 MB)</sub> | — <sub>(closed by itself)</sub> |

#### EasyFiles' engines vs. Windows' engines

| Operation | EasyFiles | Windows | Result | CPU (EasyFiles / Windows) | Memory delta |
|---|--:|--:|--:|--:|--:|
| **Copying: 10,000 small files** | **2.92 s** | 66.9 s | **23× faster** | 11.7 s / 57.2 s | +10 MB / +3 MB |
| **Copying: one 1 GB file** | 875 ms | **717 ms** | 1.2× slower | 172 ms / 195 ms | +8 MB / +0 MB |
| **Extracting a ZIP: 10,000 files** | **6.56 s** | 130.1 s | **20× faster** | 12.2 s / 121.8 s | +23 MB / +13 MB |
| **Recycle Bin: 10,000 files** | **35 ms** | 4.99 s | **141× faster** | 86 ms / 6.62 s | +0 MB / +1 MB |
| **Deleting for good: 10,000 files** | **706 ms** | 8.97 s | **13× faster** | 3.05 s / 24.5 s | +2 MB / +46 MB |
| **Moving on same drive: 10,000 files** | **21.4 s** | 50.5 s | **2.4× faster** | 20.8 s / 49.3 s | +18 MB / +261 MB |
| **Search in subfolders** | **160 ms** <sub>(123,165 items)</sub> | — | **768,805 items/s** | 172 ms | +1 MB |

#### Detailed comparison: EasyFiles v1.2.0 vs. rustyfiles vs. Windows

Same-PC comparison combining the fresh EasyFiles v1.2.0 run with the earlier `rustyfiles` and File Explorer baseline runs. Underlying Windows disk/cache speed varies between runs, so both raw times and ratios vs. Windows are shown where measured.

| Benchmark | EasyFiles v1.2.0 | `rustyfiles` | Windows / File Explorer | Winner |
|---|--:|--:|--:|---|
| **Opening: empty folder (cold)** | 294 ms | **251 ms** | 1.89 s\* | `rustyfiles` |
| **Opening: empty folder (BG)** | 145 ms | **134 ms** | 1.89 s\* | `rustyfiles` (`11 ms` gap) |
| **Opening: 1,000 files (cold)** | 356 ms | **239 ms** | 2.05 s\* | `rustyfiles` |
| **Opening: 1,000 files (BG)** | 135 ms <sub>(25 MB)</sub> | **87 ms** <sub>(55 MB)</sub> | 2.05 s\* <sub>(100 MB)</sub> | `rustyfiles` *(EasyFiles: 30 MB less RAM)* |
| **Opening: 10,000 files (cold)** | 397 ms | **261 ms** | 2.06 s\* | `rustyfiles` |
| **Opening: 10,000 files (BG)** | 150 ms | **128 ms** | 2.06 s\* | `rustyfiles` (`22 ms` gap) |
| **Opening: 100,000 files (cold)** | **429 ms** | 463 ms | 2.43 s\* | **EasyFiles** |
| **Opening: 100,000 files (BG)** | 221 ms <sub>(35 MB)</sub> | **204 ms** <sub>(37 MB)</sub> | 2.43 s\* <sub>(124 MB)</sub> | `rustyfiles` *(EasyFiles: less RAM)* |
| **Opening: 2,000 pictures (cold)** | **241 ms** <sub>(47 MB)</sub> | 339 ms <sub>(55 MB)</sub> | 2.05 s\* <sub>(101 MB)</sub> | **EasyFiles** |
| **Opening: 2,000 pictures (BG)** | 169 ms | **142 ms** | 2.05 s\* | `rustyfiles` (`27 ms` gap) |
| **Copy: 10,000 small files** | **2.92 s** <sub>(23× vs Win)</sub> | 3.17 s <sub>(19× vs Win)</sub> | 66.9 s | **EasyFiles** |
| **Copy: one 1 GB file** | **875 ms** <sub>(172 ms CPU)</sub> | 967 ms <sub>(570 ms CPU)</sub> | **717 ms** *(this run)* | **Windows** *(EasyFiles beats `rustyfiles`)* |
| **ZIP extract: 10,000 files** | 6.56 s <sub>(20× vs Win)</sub> | **6.48 s** <sub>(24× vs Win)</sub> | 130.1 s | `rustyfiles` *(80 ms gap)* |
| **Recycle Bin: 10,000 files** | **35 ms** <sub>(141× vs Win)</sub> | 73 ms <sub>(86× vs Win)</sub> | 4.99 s | **EasyFiles (2.1× faster)** |
| **Delete for good: 10,000 files** | **706 ms** <sub>(13× vs Win)</sub> | 1.04 s <sub>(7.8× vs Win)</sub> | 8.97 s | **EasyFiles (1.5× faster)** |
| **Move same drive: 10,000 files** | 21.4 s <sub>(2.4× vs Win)</sub> | **6.19 s** <sub>(21× vs Win)</sub> | 50.5 s | `rustyfiles` *(regression under fix)* |
| **Search subfolders (123,165)** | **160 ms** <sub>(768,805 items/s)</sub> | 170 ms <sub>(725,003 items/s)</sub> | — | **EasyFiles** |
| **Idle memory (Task Manager)** | **2.7 MB** <sub>(1 proc · 0% CPU)</sub> | 17.5 MB <sub>(2 procs · 0% CPU)</sub> | — | **EasyFiles (6.5× less)** |

<sub>\* File Explorer folder-open times are from the earlier same-PC run (`v1.0.0`) because File Explorer closed by itself during both the `rustyfiles` and `v1.2.0` runs. Windows engine times (`66.9 s`, `717 ms`, `130.1 s`, `4.99 s`, `8.97 s`, `50.5 s`) are from the fresh `v1.2.0` run. Task Manager reports Private Working Set after idle cache release and working-set trim (5 s after closing the last window).</sub>

#### Reference screenshots (v1.2.0)

<table>
  <tr>
    <td width="50%"><b>EasyFiles v1.2.0 idle (2.7 MB · 0% CPU)</b><br><img alt="EasyFiles v1.2.0 idle memory usage in Task Manager: 2.7 MB, 0% CPU" src="docs/readme/benchmarks/v1.2.0-idle-easyfiles.png" width="100%"></td>
    <td width="50%"><b>rustyfiles idle (17.5 MB · 0% CPU, 2 processes)</b><br><img alt="rustyfiles idle memory usage in Task Manager: 17.5 MB, 0% CPU, 2 processes" src="docs/readme/benchmarks/v1.2.0-idle-rustyfiles.png" width="100%"></td>
  </tr>
</table>

<img alt="EasyFiles v1.2.0 opening folders details: time, CPU and memory" src="docs/readme/benchmarks/v1.2.0-details.png" width="100%">
<img alt="EasyFiles v1.2.0 file engines vs Windows engines benchmark results" src="docs/readme/benchmarks/v1.2.0-engines.png" width="100%">

<details>
<summary><b>Folder-opening speed bars (v1.2.0)</b></summary>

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
