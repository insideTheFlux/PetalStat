# PetalStat

PetalStat is a Rust port of [CPU Bloom](https://github.com/dgcarr/cpu-bloom) by David Carr: a live system monitor
that draws your CPU as a glowing flower. For Windows (Intel, AMD and ARM), Linux and macOS (Apple silicon and Intel).

| | Bloom | Ridge | Lotus | Plumeria |
|---|---|---|---|---|
| **Standard build** | <img src="docs/images/petalstat-bloom.png" width="300" alt="Bloom: one petal per CPU thread around a core orb, the info panel with CPU model, threads, RAM and GPU"> | <img src="docs/images/petalstat-ridge.png" width="300" alt="Ridge: a 3D landscape with one mountain ridge per thread, the same info panel"> | <img src="docs/images/petalstat-lotus.png" width="300" alt="Lotus: a pink lotus half open on a black background, the same info panel"> | <img src="docs/images/petalstat-plumeria.png" width="300" alt="Plumeria: a white frangipani with a yellow throat on a black background, the same info panel"> |
| **With HWiNFO** | <img src="docs/images/petalstat-sensors-bloom.png" width="300" alt="Bloom with HWiNFO running: the panel adds CPU load with temperature, and a Fans line; the orb shows 30 degrees"> | <img src="docs/images/petalstat-sensors-ridge.png" width="300" alt="Ridge with HWiNFO running: the panel adds CPU temperature and fan speeds"> | <img src="docs/images/petalstat-sensors-lotus.png" width="300" alt="Lotus with HWiNFO running: the panel adds CPU temperature and fans, and the light follows the CPU temperature"> | <img src="docs/images/petalstat-sensors-plumeria.png" width="300" alt="Plumeria with HWiNFO running: the panel adds CPU temperature and fans, and the light follows the CPU temperature"> |

*Top row: the standard build, no extra hardware access. Bottom row: the `petalstat-sensors` build with HWiNFO's shared memory on, which adds CPU temperature and fan speeds. All on Windows.*

## Download and install

| For | File | State |
|---|---|---|
| **Windows**, Intel or AMD | `petalstat-<version>-windows-x64.zip` | Developed and tested on Windows 11. |
| **Windows**, ARM | `petalstat-<version>-windows-arm64.zip` | New. The tests pass on an ARM machine, but **nobody has tried its window yet**. |
| **Linux**, Intel or AMD | `petalstat-<version>-linux-x86_64.tar.gz` | New. Tested on Ubuntu 26.04 with GNOME (XWayland and Wayland windows) and on a bare X server, with an NVIDIA card. Also used on Omarchy 4.6.3 in a virtual machine (see "Omarchy and Hyprland" below). The code for AMD and Intel GPUs has only seen made-up readings so far. |
| **macOS** 12 or newer, Apple silicon and Intel | `petalstat-<version>-macos-universal.zip` | New. Runs on an Intel Mac with macOS 12.7.6. On Apple silicon an automatic test has used the window, the menu bar icon and the overlay (macOS 15), but **nobody has tried it there yet**. |

They are on the [releases page](https://github.com/insideTheFlux/PetalStat/releases), all four from version 0.3.0 on, and
all for 64-bit systems. Each has its checksum beside it (`.sha256`), and
`gh attestation verify <file> -R insideTheFlux/PetalStat` shows that GitHub built it from this repository. None of them
is signed with a developer's certificate, hence the warnings below; build from source if you prefer.

- **Windows:** unpack the zip and start `petalstat.exe`. SmartScreen shows "Run anyway", and Smart App Control may block
  it. The x64 zip also has `petalstat-sensors.exe` (see "Builds" below).
- **Linux** (glibc 2.35 or newer, as in Ubuntu 22.04 and Debian 12): unpack the archive. `./petalstat` runs from that
  folder as it is, and so does `./petalstat-sensors`; `./install.sh` puts it in the application menu, for you alone and
  without root (`./install.sh --help` has the rest: for every account, with the sensors build, removing it).
  With a glibc older than 2.39 a terminal shows a line about a "weak version" at the start, which is harmless.
- **macOS:** unpack the zip and drag PetalStat into the Applications folder. It is not notarised by Apple, so the first
  start is refused; then click "Open Anyway" in System Settings > Privacy & Security.

## What it shows

One petal per logical CPU thread (hyper-threading siblings sit side by side), with the load, RAM, GPU and CPU
temperature drawn live. Four themes, Bloom and Ridge ported from the original, Lotus and Plumeria new for this project:

| Theme | What it is |
|---|---|
| **Bloom** | Petals, a 45 s history ring, RAM and GPU arcs around a core orb coloured by temperature, and drifting particles that leave trails. |
| **Ridge** | A 3D landscape, one mountain ridge per thread. The front edge is live and scrolls back into the fog as history; a translucent sea rises with RAM. |
| **Lotus** | The same idea with a pink lotus: a closed bud that opens, turns to face you and fills out as load rises. Rendered in Blender from a procedural model made for this project. |
| **Plumeria** | A white frangipani with a yellow throat: a twisted closed bud that unwinds into a flat five-petal pinwheel as load rises. Rendered in Blender from a procedural model made for this project. |

Lotus and Plumeria play frames rendered for this project (see "Frames" below).

## Running it

```
cargo run --release                       # the window
cargo run --release -- --theme=ridge      # start in a theme (bloom, ridge, lotus, plumeria)
cargo run --release -- --overlay          # a small borderless always-on-top flower
cargo run --release -- --start-minimized  # start in the tray
cargo run --release -- --list-themes
```

A downloaded PetalStat takes the same options after its name: `petalstat --overlay`.

On Windows the exe is a windowed program: no console window opens beside it. Started from a terminal it prints there
(`--list-themes`, error messages); PowerShell does not wait for windowed programs, so its prompt may come back first.

The info panel shows what the original shows, plus the GPU temperature. The readings come from the system itself, with
nothing to install and no admin rights:

| | Windows | Linux | macOS |
|---|---|---|---|
| **GPU** | From the display driver, as in Task Manager: load and temperature. | NVIDIA and AMD cards: load, temperature and memory, from the driver. Others, such as Intel's: the load your own programs put on it. | The load, and the temperature where the Mac has a sensor for it. |
| **CPU temperature** (colours Bloom's orb, lights Lotus and Plumeria) | None, as in the original. The `sensors` build has it. | The kernel's own sensors (`coretemp`, `k10temp` and the like). | The Mac's own sensors. |
| **Load average** | Windows has none. | Yes. | Yes. |

<img src="docs/images/info-panels.png" width="448" alt="Two info panels. Top, the standard build: CPU model, 24 threads and 12 cores, RAM, and the GPU line with load and temperature. Bottom, the sensors build with HWiNFO running: the same plus a CPU line with load and temperature (11 %, 30 °C) and a Fans line (CPU 2960, CPU OPT 2202 RPM)">

Top: the standard build. Bottom: the `sensors` build on Windows while HWiNFO runs, with the CPU line and the fans line.

Builds:

- `cargo build --release` is the standard build above (`petalstat` in the release archives).
- `cargo build --release --features sensors` adds a CPU line (mean load and CPU temperature) and a fans line. The
  Windows (x64) and Linux archives have it as `petalstat-sensors`.
  - On Windows both are read from [HWiNFO](https://www.hwinfo.com) while it runs with "Shared Memory Support" on
    (without it the lines leave the readings out). Any CPU, no admin rights.
  - On Linux they come from the kernel. Laptops usually report their fans at once; most desktop boards need the driver of
    their monitoring chip loaded first, such as `sudo modprobe nct6775` for many ASUS boards (`sensors-detect` from
    lm-sensors finds the right one).
  - On macOS there is the CPU line only: the fans are not read.
- `cargo build --release --features pawnio` (Windows) adds that, plus [PawnIO](https://pawnio.eu) as a way to read the
  CPU temperature and fans without HWiNFO. Treat it as a starting point for your own hardware: what it reads depends on
  your CPU and motherboard, and you may need to add support for yours (`src/platform/windows/pawnio.rs` for the CPU,
  `src/platform/windows/superio.rs` for the fan chip). It needs PawnIO installed, PetalStat run as administrator, and
  the signed module files the code loads, from
  [PawnIO.Modules](https://github.com/namazso/PawnIO.Modules/releases), in `data\pawnio\` (not shipped with
  PetalStat; LGPL-2.1). HWiNFO stays the fallback.

### Keys

`H` HUD, `P` or Space pause, `N` next theme, `A` always on top, `S` screenshot, `T` trails (Bloom), `Esc` closes
(an open menu first). The overlay ignores every key except `N` and `Esc`, so a stray key cannot change anything.
Overlay: drag to move, scroll to resize.

### Menu, tray and the rest

A **Menu** button (top right) lists themes and has a Preferences page (Start with Windows, or Start at login elsewhere,
and Always on top), Minimize to tray and Quit; a grip in the bottom right corner resizes the window. The tray icon (on
macOS it is in the menu bar) has the same actions. A click on it brings the window back; on GNOME that takes a double
click, and on macOS a click opens the menu. Its **Show Overlay** swaps the window for the overlay, as the original's tray
does: the window waits in the tray, and bringing it back closes that overlay. One overlay runs at a time. On Windows,
minimising sends the window to the tray too. Starting a second copy shows the first instead of opening another.
Screenshots are saved as `petalstat-YYYYMMDD-HHMMSS.png` in the folder `PetalStat` in your Pictures folder.

### Windows and tray on Linux

PetalStat opens an X11 window, on a Wayland desktop too (through XWayland): a program cannot hide or place a window of
Wayland's own, nor keep it on top. Where there is no X server it opens a Wayland window. Then there is no tray icon,
"Always on top" does nothing, and the desktop decides where the overlay goes.

KDE, Xfce, Cinnamon and Ubuntu's GNOME show the tray icon. A plain GNOME needs the extension "AppIndicator and
KStatusNotifierItem Support" for it. Without a tray, minimising works as for any other window.

It draws with Vulkan, or with OpenGL where there is no Vulkan. (OpenGL works with the Mesa drivers, not with NVIDIA's.)

#### Omarchy and Hyprland

On Omarchy the tray icon is behind the small arrow at the right end of the bar. Hyprland puts the window among its tiles
like any other. Two things differ for the overlay:

- "Always on top" has no effect, and Omarchy gives the overlay a title bar and a frame. This rule at the end of
  `~/.config/hypr/hyprland.lua` keeps it bare, above the other windows and on every workspace:

  ```lua
  local petalstat_overlay = {
    match = { class = "^petalstat$", title = "^PetalStat Overlay$" },
    pin = true,
    border_size = 0,
  }
  if hl.plugin.hyprbars then
    petalstat_overlay["hyprbars:no_bar"] = true
  end
  hl.window_rule(petalstat_overlay)
  ```

- Hyprland ignores it when a program asks to be moved or resized with the mouse, so there PetalStat does it itself. In a
  tiled window the resize grip has no effect, because Hyprland decides about its size. (In version 0.3.0 neither works:
  hold Super and drag with the left button to move the overlay, or with the right button to resize the window.)

### Files it writes

| | Windows | Linux | macOS |
|---|---|---|---|
| **Settings** | `%APPDATA%\PetalStat\` | `~/.config/petalstat/` | `~/Library/Application Support/PetalStat/` |
| **Start at login**, only while it is switched on | the value `PetalStat` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` | `~/.config/autostart/petalstat.desktop` | `~/Library/LaunchAgents/io.github.insidetheflux.petalstat.plist` |

The settings are `settings.properties` (theme, always on top, same keys as the original), `window.properties` (window
size) and `overlay.properties` (overlay position and size). So that a second copy finds the first, there are also small
`petalstat-*.lock` and `.sock` files: on Linux in `$XDG_RUNTIME_DIR`, which is emptied when you log out, on macOS in the
settings folder.

On its first start PetalStat copies those three files once from `%APPDATA%\CPU Bloom\` (the folder used before the
rename, and also the original's), or on Linux from the original's `~/.config/cpu-bloom/`, if they are there. That folder
is left as it is, and so is any `CPU Bloom` value under `Run`, which may belong to the original.

### Frames (Lotus and Plumeria)

The Lotus frames are `data/lotus/{dim,bright}/lotus_NNN.jpg` (241 per light level, 1920x1080). They are looked for in
`CPU_BLOOM_DATA`, next to the program, where an installed copy has them (`share/petalstat/data` on Linux, inside the app
on macOS), in the folders above the program (a development build), and in the working directory.
Without them those themes say so and Bloom and Ridge work as usual. The frames are committed in this repository (`data/lotus`, `data/plumeria`).

## Building and testing

```
cargo build --release
cargo test                                # CPU only, no window, no real GPU (the software adapter is used)
cargo clippy --all-targets -- -D warnings
```

It takes [Rust](https://rustup.rs) 1.95 or newer and, on Linux, a C compiler to link with (`gcc`), but no development
packages: the graphics and window libraries are opened while the program runs.

The release zip for Windows comes from `scripts\release.ps1` (run it with
`powershell -NoProfile -ExecutionPolicy Bypass -File scripts\release.ps1`). It refuses uncommitted changes, runs the
checks above for both builds, checks that `THIRD-PARTY-NOTICES.txt` is current, builds `petalstat.exe` and
`petalstat-sensors.exe` in `target\dist`, and writes `dist\petalstat-<version>-windows-x64.zip` (the exes, a short
README.txt, the licences, the Rust standard library's notices and SHA256SUMS.txt) with its checksum beside it. On a PC
with an ARM processor it is `windows-arm64`. `-BasicOnly` leaves out the sensors exe, as in the release for ARM: that
build looks for what HWiNFO calls the sensors of Intel processors. The Lotus and Plumeria frames (`data/lotus`,
`data/plumeria`) always ship in the zip. The `pawnio` build is never shipped. Nothing is signed or uploaded.

`scripts/release.sh` does the same on Linux and macOS, for the system it runs on. On Linux it writes
`dist/petalstat-<version>-linux-x86_64.tar.gz` with both programs, the icons and `install.sh`. They run only where the C
library is about as new as on the system they were built on: build on Ubuntu 24.04 for glibc 2.35 and newer
(`--max-glibc=2.35` checks it). On macOS it writes `dist/petalstat-<version>-macos-universal.zip` with one PetalStat.app
for both processors (`rustup target add aarch64-apple-darwin x86_64-apple-darwin` first).

Pushing a tag such as `v0.3.0` makes GitHub build all four downloads (`.github/workflows/release.yml`), each on a
machine of its own kind, and collect them in one draft release; the tag must match the version in `Cargo.toml`.

Non-test code never panics (`unwrap`, `expect` and `panic!` are denied by lint); a missing sensor is `NaN`/"n/a",
never zero. The only `unsafe` code is in `src/platform/`: in `windows/`, `unix/clock.rs`, `linux/display.rs` and
`macos/app.rs`, each block with a `// SAFETY:` comment. How the systems differ is described in `src/platform/mod.rs`
(readings, folders, start at login), `src/host/desktop/mod.rs` (windows) and `src/host/tray/mod.rs`.

Test hooks (environment variables), for looking at the result without touching the desktop:

| Variable | Effect |
|---|---|
| `CPU_BLOOM_FAKE_LOAD` | `0.5`, or `0:0,2:1,8:1,10:0` (seconds:value points), replaces the CPU load. |
| `CPU_BLOOM_FAKE_TEMP` | The same for CPU temperature. |
| `CPU_BLOOM_SNAPSHOT=<png>` | Draw headlessly for 8 s, save a PNG, print fps, quit. |
| `CPU_BLOOM_SNAPSHOT_SIZE=3840x2160`, `CPU_BLOOM_SNAPSHOT_SECONDS=<s>` | Size and duration of the snapshot. |
| `CPU_BLOOM_RECORD=<dir>` | A JPEG every 100 ms for 15 s. |
| `CPU_BLOOM_EXIT_AFTER=<s>` | Close the window after that many seconds. |
| `CPU_BLOOM_AUTO_SCREENSHOT=<s>`, `CPU_BLOOM_PICTURES=<dir>` | Take one screenshot after that long; where screenshots go. |
| `CPU_BLOOM_MEMLOG=<file>` | Append the program's memory use and open handle count to the file once a minute. |
| `CPU_BLOOM_GPU_REPORT=1` | On exit, print what the GPU memory allocator holds (blocks, allocations by name). |
| `CPU_BLOOM_GPU_TIMING=1` | On exit, print the average GPU time of each render pass (needs timestamp queries on the adapter). |
| `CPU_BLOOM_MSAA=1\|2\|4` | Edge smoothing samples (default 4, as the original); fewer use less GPU memory. |
| `CPU_BLOOM_BACKEND=vulkan\|dx12\|metal\|gl\|all` | Force one graphics backend (default: Vulkan first, on macOS Metal, then the others). |
| `CPU_BLOOM_WINDOWING=x11\|wayland` | Linux: force one kind of window (default: X11 where there is an X server). |

## Credit and licence

The design, themes and artwork come from CPU Bloom, Copyright (c) 2026 David Carr, MIT licence. This port keeps that
notice (`LICENSE`, `NOTICE`). The port's own code is also MIT. The user interface font is Ubuntu Sans under the
Ubuntu Font Licence 1.0 (`assets/fonts/`). The program icon is drawn by this project's own code (`src/icon.rs`).
The libraries used (wgpu, winit, glyphon, sysinfo, image; the `windows` crate, tray-icon and winresource on Windows;
ksni, x11rb and nvml-wrapper on Linux; tray-icon and the objc2 crates on macOS; and their dependencies) are under
permissive licences: MIT, Apache-2.0, BSD, Zlib, ISC, Unicode-3.0, the Unlicense, or a choice that includes one of those
(audited 2026-12-24; no GPL, LGPL or AGPL code). `self_cell` offers Apache-2.0 or GPL-2.0 and is used under Apache-2.0.
`THIRD-PARTY-NOTICES.txt` holds the copyright and licence texts of every library in the programs for the three systems,
the font and the Rust standard library; `scripts/third-party-notices.ps1` regenerates it when the dependencies change
(it runs in PowerShell 7 on Linux and macOS too).

The name "CPU Bloom" belongs to the original project; this port is called PetalStat.
