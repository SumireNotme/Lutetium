# Lutetium changelog

## 1.0.0 · December 27, 2026

First stable Windows 11 x64 release. Both executables now carry Windows file and product version metadata. The focus engine, user interface code, settings schema, IPC protocol and locked dependencies are unchanged from the accepted 0.2.1 build.

## 0.2.1 · December 26, 2026 · internal release candidate

- Kept manual focus protection through brief changes in window visibility. Cancelling a switch with Escape no longer interferes with a later manual selection.
- Rechecked target eligibility just before activation and tightened history handling when a window moves between displays.
- Made failed settings writes visible. Improved startup registration recovery and handling of a missing engine.
- Improved diagnostic reports and retries after a failed Capture.

## Earlier pre-releases

| Version | Build date | Milestone |
| --- | --- | --- |
| **[0.2.0](https://github.com/SumireNotme/Lutetium/releases/tag/v0.2.0)** | Dec 20, 2026 | Local beta: stronger startup handling, tray recovery and expanded diagnostic coverage. |
| **[0.1.5](https://github.com/SumireNotme/Lutetium/releases/tag/v0.1.5)** | Dec 20, 2026 | Introduced Restore on entry and per-display focus history. |
| **[0.1.4](https://github.com/SumireNotme/Lutetium/releases/tag/v0.1.4)** | Dec 19, 2026 | Updated manual focus protection and regression coverage. |
| **[0.1.3](https://github.com/SumireNotme/Lutetium/releases/tag/v0.1.3)** | Dec 19, 2026 | Added focus lock, configurable shortcuts, application exclusions, manual selection protection and OSD. |
| **[0.1.2](https://github.com/SumireNotme/Lutetium/releases/tag/v0.1.2)** | Dec 18, 2026 | Improved diagnostic evidence and activation timing analysis. |
| **[0.1.1](https://github.com/SumireNotme/Lutetium/releases/tag/v0.1.1)** | Dec 18, 2026 | Introduced per-monitor focus modes and stale-request cancellation. |
| **[0.1.0](https://github.com/SumireNotme/Lutetium/releases/tag/v0.1.0)** | Dec 18, 2026 | First local test build: hover-to-focus, delay, Ctrl pause, GUI and tray. |
