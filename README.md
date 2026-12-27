<div align="center">
  <img src="assets/lutetium.svg" alt="Lutetium logo" width="96" height="96">
  <h1>Lutetium</h1>
  <p><strong>Switch windows without a click.</strong></p>
  <p>A portable focus-management utility for Windows 11.</p>
  <p>Windows 11 x64 · Rust · GPL-3.0-only</p>
  <p><a href="#features">Features</a> · <a href="#installation">Installation</a> · <a href="#release-history">Release history</a></p>
</div>

**[Download Lutetium 1.0.0 for Windows 11 x64](https://github.com/SumireNotme/Lutetium/releases/download/v1.0.0/Lutetium-1.0.0-win-x64.zip)** · [Release notes](https://github.com/SumireNotme/Lutetium/releases/tag/v1.0.0) · [SHA-256](https://github.com/SumireNotme/Lutetium/releases/download/v1.0.0/Lutetium-1.0.0-win-x64.sha256) · [Watch the trailer (MP4, 25 s)](https://github.com/SumireNotme/Lutetium/releases/download/v1.0.0/Lutetium-1.0.0-trailer.mp4)

## Why Lutetium?

Moving between windows should not require an extra click every time. Lutetium brings focus to eligible windows as you move the pointer, while letting you decide where and when automatic focus is useful. It is designed especially for multi-monitor workflows, with a graphical settings window and a background engine accessible from the system tray.

## Features

| Feature | How it works |
| --- | --- |
| Hover-to-focus | Focus an eligible window after a configurable delay. |
| Per-monitor modes | **Always** follows the pointer, **Restore on entry** returns focus to the last active window on a display once per entry, and **Disabled** leaves a display alone. |
| Manual focus protection | Temporarily preserves an explicit window selection, such as Alt+Tab or a taskbar choice. |
| Temporary controls | Hold Left Ctrl to pause, use a configurable shortcut to lock focus, or exclude individual applications. |
| Portable operation | Settings are kept beside the application. No administrator privileges are required for ordinary use. |
| Local diagnostics | Use Capture to save a report when a switch surprises you. Reports can reveal activity patterns and should be kept private. |

Read documentation on a secondary display, then move the pointer back to the main display. In Restore on entry mode, Lutetium attempts to reactivate the last eligible window there, instead of automatically switching to whatever happens to be beneath the pointer. If that window is no longer available, the engine checks the pointer's current target.

<p align="center">
  <a href="assets/window-focus.png"><img src="assets/window-focus.png" alt="Window Focus settings with two example displays" width="48%"></a>
  <a href="assets/hotkeys.png"><img src="assets/hotkeys.png" alt="Hotkeys and application exclusions" width="48%"></a>
</p>

## Installation

1. Download the [portable ZIP](https://github.com/SumireNotme/Lutetium/releases/download/v1.0.0/Lutetium-1.0.0-win-x64.zip) and extract all five files together into a writable folder.
2. Exit other focus utilities and older copies of Lutetium. Run `Lutetium.exe` as your normal user.
3. Open **Window Focus**, enable it and choose a mode for each display. Start with the default delay of 100 ms.
4. Close the settings window to keep the engine running in the tray. Choose **Exit** from the tray to stop it.

On a clean installation, automatic focus and **Start with Windows** are off. When upgrading, exit first and copy only `data\settings.toml` into the new folder's `data` directory. Saved settings take effect immediately. Launch the new copy once to refresh an enabled startup entry. For removal, disable startup, exit and remove the folder when you no longer need its local data.

### Default shortcuts

| Shortcut | Action |
| --- | --- |
| `Left Ctrl` (hold) | Pause automatic focus |
| `Win` + `Shift` + `Q` | Toggle temporary focus lock |
| `Win` + `Ctrl` + `Shift` + `Q` | Toggle an exclusion for the active application |
| `Win` + `Alt` + `F10` | Mark an incident in diagnostics |

### Limits and privacy

- Windows can refuse activation of protected or unresponsive windows. Pause focus when using fullscreen applications that must stay active. Display history lasts until the engine exits.
- Both executables are unsigned. Windows or antivirus software may warn about them or quarantine a file. Check the [published SHA-256](https://github.com/SumireNotme/Lutetium/releases/download/v1.0.0/Lutetium-1.0.0-win-x64.sha256) with `Get-FileHash .\Lutetium-1.0.0-win-x64.zip -Algorithm SHA256` and review protection history if a file is missing. Keep security controls enabled.
- Settings and diagnostics stay in `data` beside the executables. Full Trace is on by default and records detailed timing when focus is enabled. Settings can contain application paths and logs can reveal activity patterns. Keep them private.

See the [quick start](docs/START.txt) or [инструкция на русском](docs/START-RU.txt) for more details.

## Build from source

Use Windows 11 x64, stable Rust for `x86_64-pc-windows-msvc`, Visual Studio C++ Build Tools, the Windows SDK, PowerShell 7 and Python 3.11 or later. Close Lutetium before testing or packaging. From the repository root in an x64 developer PowerShell session, run

```powershell
. .\scripts\env.ps1
cargo test --locked --workspace --release -- --test-threads=1
.\scripts\release.ps1 -StageOnly
```

The script uses the locked workspace, builds both executables, checks notices and writes the portable ZIP and hashes to `work\package-1.0.0`. Cargo downloads dependencies as needed. The [source package](https://github.com/SumireNotme/Lutetium/releases/download/v1.0.0/Lutetium-1.0.0-source.zip) also includes the original crate archives for the Windows release and its build dependencies. Their checksums are in `Cargo.lock`.

## Release history

The dates below are the original build dates. The seven earlier releases preserve the original ZIPs, source snapshots and checksums. For older builds, use the named source ZIP attached to each release. See the [changelog](CHANGELOG.md) for the final stabilization work.

| Version | Build date | Milestone |
| --- | --- | --- |
| **[1.0.0](https://github.com/SumireNotme/Lutetium/releases/tag/v1.0.0)** | Dec 27, 2026 | First stable release with the focus and recovery fixes tested in 0.2.1. |
| **[0.2.0](https://github.com/SumireNotme/Lutetium/releases/tag/v0.2.0)** | Dec 20, 2026 | Local beta: stronger startup handling, tray recovery and expanded diagnostic coverage. |
| **[0.1.5](https://github.com/SumireNotme/Lutetium/releases/tag/v0.1.5)** | Dec 20, 2026 | Introduced Restore on entry and per-display focus history. |
| **[0.1.4](https://github.com/SumireNotme/Lutetium/releases/tag/v0.1.4)** | Dec 19, 2026 | Updated manual focus protection and regression coverage. |
| **[0.1.3](https://github.com/SumireNotme/Lutetium/releases/tag/v0.1.3)** | Dec 19, 2026 | Added focus lock, configurable shortcuts, application exclusions, manual selection protection and OSD. |
| **[0.1.2](https://github.com/SumireNotme/Lutetium/releases/tag/v0.1.2)** | Dec 18, 2026 | Improved diagnostic evidence and activation timing analysis. |
| **[0.1.1](https://github.com/SumireNotme/Lutetium/releases/tag/v0.1.1)** | Dec 18, 2026 | Introduced per-monitor focus modes and stale-request cancellation. |
| **[0.1.0](https://github.com/SumireNotme/Lutetium/releases/tag/v0.1.0)** | Dec 18, 2026 | First local test build: hover-to-focus, delay, Ctrl pause, GUI and tray. |

## License

Lutetium's own code is licensed under the [GNU General Public License v3.0 only](LICENSE) (GPL-3.0-only). Third-party notices are included with the original Windows packages. All builds are provided without warranty.
