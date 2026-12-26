<div align="center">
  <img src="assets/lutetium.svg" alt="Lutetium logo" width="96" height="96">
  <h1>Lutetium</h1>
  <p><strong>Switch windows without a click.</strong></p>
  <p>A portable focus-management utility for Windows 11.</p>
  <p>Windows 11 x64 · Rust · GPL-3.0-only</p>
  <p><a href="#features">Features</a> · <a href="#installation">Installation</a> · <a href="#release-history">Release history</a></p>
</div>

> **Development preview.** The seven downloads in this repository are archived pre-release builds. Version 0.2.1 is in development; no stable 1.0 release has been published yet. Archived builds may contain known issues.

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
| Local diagnostics | Optional diagnostic reporting helps investigate focus behaviour. Reports can reveal activity patterns and should be kept private. |

**Example:** read documentation on a secondary display, then move the pointer back to the main display. In Restore on entry mode, Lutetium attempts to reactivate the last eligible window there, instead of automatically switching to whatever happens to be beneath the pointer. If that window is no longer available, the engine checks the pointer's current target.

## Installation

1. Open the **[Releases](https://github.com/SumireNotme/Lutetium/releases)** section and choose an archived build. Read its release notes first.
2. Download `Lutetium-<version>-win-x64.zip` and extract all files together into a writable folder.
3. Exit other focus-switching utilities, then run `Lutetium.exe`.
4. Open **Window Focus**, enable the feature, and choose a mode for each display.

On a clean 0.2.0 installation, automatic focus is off until explicitly enabled. Existing settings may be retained when moving or updating a portable installation. To remove Lutetium, first disable **Start with Windows**, select **Exit** from the tray, and then remove its folder if you no longer need its local settings or reports.

Default shortcuts in 0.2.0:

| Shortcut | Action |
| --- | --- |
| `Left Ctrl` (hold) | Pause automatic focus |
| `Win` + `Shift` + `Q` | Toggle temporary focus lock |
| `Win` + `Ctrl` + `Shift` + `Q` | Toggle an exclusion for the active application |

The shortcuts and available controls may differ in older versions. Windows can refuse activation of some windows, and historical builds are not guaranteed to handle every application or desktop state.

## Release history

The archive preserves the project's original development milestones. These are local build dates, not the dates on which the archives were uploaded to GitHub. Each archived release includes the original portable ZIP, a source snapshot, and SHA-256 checksums. Download the named source ZIP from the release assets rather than GitHub’s automatically generated source archive.

| Version | Build date | Milestone |
| --- | --- | --- |
| **[0.2.0](https://github.com/SumireNotme/Lutetium/releases/tag/v0.2.0)** | Dec 20, 2026 | Local beta: stronger startup handling, tray recovery and expanded diagnostic coverage. |
| **[0.1.5](https://github.com/SumireNotme/Lutetium/releases/tag/v0.1.5)** | Dec 20, 2026 | Introduced Restore on entry and per-display focus history. |
| **[0.1.4](https://github.com/SumireNotme/Lutetium/releases/tag/v0.1.4)** | Dec 19, 2026 | Updated manual focus protection and regression coverage. |
| **[0.1.3](https://github.com/SumireNotme/Lutetium/releases/tag/v0.1.3)** | Dec 19, 2026 | Added focus lock, configurable shortcuts, application exclusions, manual selection protection and OSD. |
| **[0.1.2](https://github.com/SumireNotme/Lutetium/releases/tag/v0.1.2)** | Dec 18, 2026 | Improved diagnostic evidence and activation timing analysis. |
| **[0.1.1](https://github.com/SumireNotme/Lutetium/releases/tag/v0.1.1)** | Dec 18, 2026 | Introduced per-monitor focus modes and stale-request cancellation. |
| **[0.1.0](https://github.com/SumireNotme/Lutetium/releases/tag/v0.1.0)** | Dec 18, 2026 | First local test build: hover-to-focus, delay, Ctrl pause, GUI and tray. |

## License

Lutetium's own code is licensed under the [GNU General Public License v3.0 only](LICENSE) (GPL-3.0-only). Third-party notices are included with the original Windows packages. Archived builds are provided without warranty.
