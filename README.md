# NocturnVR

A zero-overhead, event-driven Rust circadian display filter and VR sleep daemon for **SteamVR** (**Windows & Linux `x86_64`**).

NocturnVR lowers CIE S 026 Melanopic EDI with minimal visual distortion using Kang et al. (2002) Planckian locus colorimetry and coupled luminance scaling over SteamVR's native compositor gains (`hmdDisplayColorGain{R,G,B}`)—delivering **`0.00 ms` GPU overhead** with no overlay quads or custom shaders.

---

## Key Features

- **Hardware-Verified Zero GPU Overhead**: Drives SteamVR's native `hmdDisplayColorGain{R,G,B}` settings directly via raw C-ABI (`FnTable:IVRSettings_003`). Only writes IPC updates when any channel shifts by more than `0.002`.
- **Event-Driven & Minimum-Energy Idle (Zero Polling)**:
  - **Windows (`x86_64-pc-windows-msvc`)**: Blocks indefinitely on `WaitForMultipleObjects(..., INFINITE)` across an absolute coalesced timer (`SetWaitableTimerEx`), an auto-reset event (`CreateEventW`), kernel process handles on `vrmonitor.exe` / `vrserver.exe` (`OpenProcess(PROCESS_SYNCHRONIZE)`), and SteamVR log-directory creation events (`FindFirstChangeNotificationA` + `vrserver.txt` timestamp check). Opts into Windows **EcoQoS / Efficiency Mode** (`ProcessPowerThrottling`) and never raises OS timer tick resolution.
  - **Linux (`x86_64-unknown-linux-gnu`)**: Blocks indefinitely on `epoll_wait(..., -1)` across `timerfd`, `eventfd`, `pidfd_open` (`SYS_PIDFD_OPEN`) on `vrmonitor` / `vrserver`, and `inotify` on the SteamVR log directory, with `PR_SET_TIMERSLACK` (`1s`) for tickless `NO_HZ` kernels.
  - **Analytical Next-Transition Deadlines**: Fixed modes (`Day`, `Evening`, `Night`, `DeepSleep`, `Off`, `Custom`) disarm the timer completely (**0 wakeups** until a user or SteamVR event). `Auto` computes the exact next `0.002` gain-threshold crossing or schedule boundary.
- **Automatic SteamVR Auto-Launch Installation**: Registers `nocturnvr.vrmanifest` directly in SteamVR's `appconfig.json` and `vrappconfig/nocturn.vr.daemon.vrappconfig` (working even when SteamVR is closed) so **NocturnVR** appears under **SteamVR Settings → Startup / Shutdown → Choose Startup Overlay Apps**.
- **Two Build Modes from One Core**:
  - **Full Desktop (`default = ["control"]`)**: Background daemon (`nocturnvr`) with a cross-platform taskbar/system tray icon (Win32 `Shell_NotifyIconW` on Windows, D-Bus `ksni` StatusNotifierItem on Linux) and a synchronous terminal CLI (`nocturnctl`) over local IPC (`\\.\pipe\nocturnvr` / Unix socket).
  - **Pure `#![no_std]` Headless (`--no-default-features`)**: Compiles `nocturnvr` with `#![no_std]`, `#![no_main]`, zero heap allocation, and `KERNEL32.dll`-only imports (`~9 KB` Windows release binary).

---

## Quick Start

### 1. Build Release Binaries

```bash
git clone https://github.com/SymphonyVR/NocturnVR.git
cd NocturnVR
cargo build --release
```

Outputs:
- **Windows**: `target\release\nocturnvr.exe` (tray daemon) & `target\release\nocturnctl.exe` (terminal CLI)
- **Linux**: `target/release/nocturnvr` & `target/release/nocturnctl`

*(Optional pure `#![no_std]` headless build: `cargo build --release --no-default-features --bin nocturnvr`)*

### 2. Auto-Install with SteamVR

Run `nocturnvr` once (or run `--install`):

**Windows (PowerShell):**
```powershell
.\target\release\nocturnvr.exe
```

**Linux:**
```bash
./target/release/nocturnvr
```

On first launch, NocturnVR automatically:
1. Locates your SteamVR `config` directory via `openvrpaths.vrpath`.
2. Writes `nocturnvr.vrmanifest` alongside the executable.
3. Registers `nocturnvr.vrmanifest` in `<Steam>/config/appconfig.json` and writes `<Steam>/config/vrappconfig/nocturn.vr.daemon.vrappconfig` with `"autolaunch": true`.
4. Starts the tray icon and waits for SteamVR (or attaches immediately if SteamVR is already running).

Once configured, SteamVR launches `nocturnvr --autolaunch` automatically on VR startup, and NocturnVR restores neutral `(1.0, 1.0, 1.0)` gains and exits cleanly when SteamVR shuts down. If you toggle **NocturnVR** off in SteamVR Settings or run `--uninstall`, NocturnVR respects your choice on subsequent runs.

### 3. Moving or Uninstalling

- **Moved to a new folder**: Run `nocturnctl --install` (or `nocturnvr --install`) from the new folder.
- **Uninstall from SteamVR**:
  ```powershell
  .\target\release\nocturnctl.exe --uninstall
  ```

---

## Lighting Modes & Default Circadian Schedule

In **`Auto`** mode, NocturnVR smoothly ramps CCT and luminance using a $C^1$ smoothstep curve $s = t^2(3 - 2t)$ with midnight wrap-around support:

| Time Window | Behavior |
| --- | --- |
| `10:00` – `00:30` | **Daylight hold**: `6500K`, luminance `1.00` (`(1.0, 1.0, 1.0)`) |
| `00:30` – `03:00` | **Smoothstep ramp**: `6500K / 1.00` $\rightarrow$ `2500K / 0.65` |
| `03:00` – `10:00` | **Night hold**: `2500K`, luminance `0.65` |

Available modes (selectable via the tray menu or `nocturnctl`):

| Mode | CCT | Luminance |
| --- | --- | --- |
| `auto` | Scheduled | Scheduled |
| `day` | `6500K` | `1.00` |
| `evening` / `warm` | `3200K` | `0.85` |
| `night` | `2500K` | `0.65` |
| `sleep` / `deepsleep` | `1900K` | `0.45` |
| `off` | Neutral bypass | `1.00` |
| `set <cct> [lum]` | `1667`–`25000K` | `0.05`–`1.00` |

---

## CLI Reference

```text
Usage:
  nocturnctl <COMMAND>   (or: nocturnvr <COMMAND>)

Commands:
  status                           Show active mode, CCT, luminance, RGB gains, and SteamVR status
  mode <auto|day|evening|night|sleep|off>
                                   Switch lighting mode on the running daemon
  set <cct> [lum]                  Set custom CCT (1667..25000 K) and luminance (0.05..1.0)
  --install | --register           Install nocturnvr.vrmanifest for SteamVR auto-launch
  --uninstall | --unregister       Remove nocturnvr.vrmanifest from SteamVR
  quit                             Restore neutral display gains and stop the daemon
  help | --help                    Show this help message
```

---

## Project Structure

```text
NocturnVR/
├── Cargo.toml             # Core no_std + optional `control` feature, release size opts
├── build.rs               # Windows MSVC /NODEFAULTLIB & Linux linker setup for no_std
├── nocturnvr.vrmanifest   # SteamVR auto-launch manifest template
└── src/
    ├── lib.rs             # Crate root (#![no_std] when `control` feature is disabled)
    ├── color.rs           # Pure f32 Kang (2002) Planckian locus -> XYZ -> Linear sRGB
    ├── schedule.rs        # Smoothstep schedule, midnight wrap-around, next-wake bisection
    ├── openvr.rs          # Raw C-ABI dynamic loader + FnTable vtables (Win + Linux)
    ├── reactor.rs         # Zero-polling kernel event reactor + EcoQoS / timer coalescing
    ├── manifest.rs        # SteamVR appconfig.json & vrappconfig atomic installer
    ├── ipc.rs             # Windows Named Pipe / Linux Unix domain socket IPC
    ├── daemon.rs          # Event-driven VR worker & state synchronization
    ├── tray.rs            # Windows Shell_NotifyIconW / Linux ksni tray UI
    ├── cli.rs             # Shared CLI command dispatcher
    ├── main.rs            # Daemon & headless #![no_std] entry points
    └── bin/nocturnctl.rs  # Synchronous console CLI binary
```

---

## Credits

Developed by **SymphonyVR**, with AI development assistance from **Gemini 4 Neon** and **Gemini 4 Hydrogen**.
