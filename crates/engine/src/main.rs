#![windows_subsystem = "windows"]
mod config;
mod displays;
mod focus;
mod history;
mod hotkeys;
mod osd;
mod platform;
mod protection;
mod runtime;
mod trace;
mod tray;
use common::{Command, Settings, VERSION, View, ipc};
use std::{
    ptr::{null, null_mut},
    sync::{Arc, Mutex, atomic::Ordering::*, mpsc::*},
    time::Duration,
};
use windows_sys::Win32::UI::{HiDpi::*, WindowsAndMessaging::*};
const STARTUP_WARNING: &str =
    "A Windows startup entry already exists. Enable startup, then disable it to remove the entry.";
const OFF_WARNING: &str =
    "Off for this session only. Settings were not saved. Restart may turn focus on.";
fn unsaved_off(previously_enabled: bool, requested_enabled: bool, failed: bool) -> bool {
    previously_enabled && !requested_enabled && failed
}
fn update_error(error: &str, previous: &str, off_failed: bool) -> String {
    if off_failed || (!error.is_empty() && previous == OFF_WARNING) {
        OFF_WARNING.into()
    } else {
        error.into()
    }
}
fn update(
    keys: &mut hotkeys::Registry,
    view: &runtime::Shared,
    tr: &trace::Trace,
    revision: u64,
    c: Settings,
) {
    let before = view.lock().unwrap().clone();
    let mut attempted = false;
    let mut error = "";
    if c.shortcuts[0] == c.shortcuts[1] || !c.shortcuts.into_iter().all(common::Shortcut::valid) {
        error = "Use different shortcuts. Win + Alt + F10 is reserved for diagnostics.";
    } else if revision != before.revision || !c.valid() {
        error = "Stale or invalid settings. Try again.";
    } else if !keys.prepare(c.shortcuts) {
        error = "Shortcut unavailable. Choose a different combination.";
    } else {
        attempted = true;
        let startup = c.start_with_windows != before.settings.start_with_windows;
        platform::gate(focus::OFF, true);
        let registration = startup
            .then(|| config::startup(c.start_with_windows))
            .transpose();
        match registration {
            Err(_) => error = "Could not change Windows startup.",
            Ok(old) if config::save(&common::data(), &c).is_err() => {
                error = "Could not save settings. Check write access.";
                if let Some(value) = old
                    && config::rollback_startup(value.as_deref()).is_err()
                {
                    tr.simple("startup_rollback_failed");
                    error = "Settings and startup rollback failed. Check Windows startup.";
                }
            }
            Ok(_) => {}
        }
        if error.is_empty() {
            platform::invalidate();
            tr.configure(&c);
            let mut v = view.lock().unwrap();
            v.revision += 1;
            v.settings = c.clone();
            platform::gate(focus::OFF, false);
        } else if before.settings.enabled && c.enabled {
            platform::gate(focus::OFF, false);
        }
    }
    let unsaved_off = unsaved_off(
        before.settings.enabled,
        c.enabled,
        attempted && !error.is_empty(),
    );
    if unsaved_off {
        platform::gate(focus::OFF, true);
        let mut v = view.lock().unwrap();
        v.settings.enabled = false;
        v.revision += 1;
        tr.configure(&v.settings);
    }
    if !error.is_empty() {
        tr.simple(match error {
            "Shortcut unavailable. Choose a different combination." => "shortcut_unavailable",
            "Use different shortcuts. Win + Alt + F10 is reserved for diagnostics." => {
                "shortcut_invalid"
            }
            "Could not change Windows startup." => "startup_failed",
            "Could not save settings. Check write access." => "save_failed",
            _ if revision != before.revision => "revision_stale",
            _ => "settings_invalid",
        });
    }
    let mut v = view.lock().unwrap();
    keys.commit(v.settings.shortcuts);
    v.available = keys.available();
    v.error = if !unsaved_off
        && before.error.ends_with(STARTUP_WARNING)
        && before.settings.start_with_windows == c.start_with_windows
    {
        if error.is_empty() {
            STARTUP_WARNING.into()
        } else {
            format!("{error} {STARTUP_WARNING}")
        }
    } else {
        update_error(error, &before.error, unsaved_off)
    };
}
fn shortcut(
    action: hotkeys::Action,
    keys: &mut hotkeys::Registry,
    view: &runtime::Shared,
    tr: &trace::Trace,
) -> Option<osd::Toast> {
    let fg = platform::foreground();
    if unsafe { !GetPropW(fg.raw(), windows_sys::w!("LutetiumCapturing")).is_null() } {
        return None;
    }
    let title = match action {
        hotkeys::Action::Lock => {
            let on = platform::GATE.fetch_xor(focus::LOCK, SeqCst) & focus::LOCK == 0;
            platform::invalidate();
            tr.simple(if on { "lock_on" } else { "lock_off" });
            if on {
                "Focus locked."
            } else {
                "Focus unlocked."
            }
        }
        hotkeys::Action::Exclude => {
            platform::gate(focus::OFF, true);
            let mut v = view.lock().unwrap().clone();
            let result = if let Some(app) =
                common::apps::identify(fg.hwnd).filter(|_| platform::foreground() == fg)
            {
                let list = &mut v.settings.excluded;
                let title = if let Some(i) = list.iter().position(|a| a.matches(&app)) {
                    list.remove(i);
                    "App included."
                } else {
                    list.push(app);
                    "App excluded."
                };
                update(keys, view, tr, v.revision, v.settings);
                let after = view.lock().unwrap();
                if after.revision > v.revision
                    && (after.error.is_empty() || after.error == STARTUP_WARNING)
                {
                    tr.simple("exclusion_changed");
                    title
                } else {
                    "Could not save exclusion."
                }
            } else {
                "App unavailable."
            };
            platform::gate(focus::OFF, false);
            result
        }
    };
    let toast = osd::Toast::show(fg.raw(), title);
    if toast.is_none() {
        tr.simple("osd_failed");
    }
    toast
}
fn run() -> Result<(), &'static str> {
    let (_lock, exists) = ipc::instance("engine").map_err(|_| "Instance check failed")?;
    if exists {
        return Ok(());
    }
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mut tray = tray::Tray::new()?;
    let dir = common::data();
    let (cfg, mut error) = config::load(&dir);
    if !dir.join("settings.toml").exists() && config::save(&dir, &cfg).is_err() {
        error = "Settings directory is read-only".into();
    }
    let registration = if cfg.start_with_windows {
        config::startup(true).map(|_| None)
    } else {
        config::registration()
    };
    let warning = match registration {
        Ok(Some(_)) => STARTUP_WARNING,
        Ok(None) => "",
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
            "Conflicting Windows startup entry left unchanged."
        }
        Err(_) => "Could not verify or update Windows startup.",
    };
    if !warning.is_empty() {
        if !error.is_empty() {
            error.push(' ');
        }
        error.push_str(warning);
    }
    let mut keys = hotkeys::Registry::start(tray.h, cfg.shortcuts);
    let (tr, writer, observer) = trace::start(&cfg);
    if !tray.notifications {
        tr.simple("session_listener_failed")
    }
    if !error.is_empty() {
        tr.simple("configuration_error")
    }
    if keys.available().contains(&false) {
        tr.simple("shortcut_unavailable")
    }
    let view = Arc::new(Mutex::new(View {
        version: VERSION,
        settings: cfg,
        revision: 1,
        monitors: Vec::new(),
        status: "Starting".into(),
        error,
        marker: tray.marker,
        diagnostics: tr.health(),
        stopping: false,
        locked: false,
        available: keys.available(),
    }));
    tr.simple("start");
    if !tray.marker {
        tr.simple("marker_unavailable");
    }
    let t = tr.clone();
    let v = view.clone();
    let displays = displays::start(tr.clone(), view.clone());
    let focus = std::thread::spawn(move || runtime::run(t, v));
    let (send, requests) = sync_channel::<(Command, Sender<()>)>(4);
    let t = tr.clone();
    let v = view.clone();
    std::thread::spawn(move || {
        if ipc::serve(|cmd| {
            let mut issue = None;
            if t.quit.load(Acquire) {
                let mut snapshot = v.lock().unwrap().clone();
                snapshot.stopping = true;
                return snapshot;
            }
            match cmd {
                Command::State => {}
                Command::Report => {
                    t.captured.store(false, Release);
                    t.report.store(true, Release);
                    t.simple("report");
                }
                _ => {
                    let (tx, rx) = channel();
                    if send.try_send((cmd, tx)).is_ok() {
                        if rx.recv_timeout(Duration::from_millis(1500)).is_err() {
                            t.simple("ipc_timeout");
                            issue = Some("Request timed out. Check the current setting.");
                        }
                    } else {
                        t.simple("ipc_busy");
                        issue = Some("Engine busy. Try again.");
                    }
                }
            }
            let mut snapshot = v.lock().unwrap().clone();
            if let Some(msg) = issue {
                snapshot.error = msg.into()
            }
            snapshot.diagnostics = t.health();
            snapshot
        })
        .is_err()
        {
            t.simple("ipc_error");
            v.lock().unwrap().error = "Local pipe unavailable".into();
        }
    });
    let mut toast = None;
    let mut last = String::new();
    let mut retry = 0u32;
    let mut resource_due = 0;
    let mut retry_at = 0;
    loop {
        let mut msg = MSG::default();
        unsafe {
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_HOTKEY
                    && let Some(action) = keys.action(msg.wParam as i32, msg.lParam)
                {
                    toast = shortcut(action, &mut keys, &view, &tr);
                    continue;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if let Ok((cmd, ack)) = requests.try_recv() {
            match cmd {
                Command::Apply { revision, settings } => {
                    update(&mut keys, &view, &tr, revision, settings)
                }
                Command::Exit => view.lock().unwrap().stopping = true,
                _ => {}
            }
            let _ = ack.send(());
        }
        let v = view.lock().unwrap().clone();
        if tr.now() >= resource_due {
            trace::resources(&tr);
            resource_due = tr.now() + 30000;
        }
        let (mut action, dropped) = tray::next();
        if dropped != 0 {
            tr.log("tray_events_lost", Default::default(), 0, dropped)
        }
        if action == 6 {
            tr.simple("tray_menu");
            action = tray.menu(v.settings.enabled);
        }
        match action {
            1 => {
                if std::process::Command::new(common::home().join("Lutetium.exe"))
                    .spawn()
                    .is_err()
                {
                    tr.simple("gui_launch_failed");
                    unsafe {
                        MessageBoxW(
                            null_mut(),
                            windows_sys::w!(
                                "Cannot open Lutetium.exe. Check the portable package and antivirus history."
                            ),
                            windows_sys::w!("Lutetium"),
                            MB_ICONERROR,
                        );
                    }
                }
            }
            2 => {
                let mut c = v.settings.clone();
                c.enabled = !c.enabled;
                update(&mut keys, &view, &tr, v.revision, c);
                let error = view.lock().unwrap().error.clone();
                if error == OFF_WARNING {
                    unsafe {
                        MessageBoxW(
                            null_mut(),
                            ipc::wide(&error).as_ptr(),
                            windows_sys::w!("Lutetium"),
                            MB_ICONWARNING,
                        );
                    }
                }
            }
            3 => {
                tr.captured.store(false, Release);
                tr.report.store(true, Release);
                tr.simple("report");
            }
            4 => view.lock().unwrap().stopping = true,
            5 => tr.simple("marker"),
            7 => tr.simple("explorer_restart"),
            8 => tr.simple("session_change"),
            9 => tr.simple("suspend"),
            10 => tr.simple("resume"),
            _ => {}
        }
        if v.stopping {
            break;
        }
        let live = if tr.status_epoch.load(Acquire) == platform::EPOCH.load(SeqCst) {
            v.status.as_str()
        } else {
            "Checking focus…"
        };
        if toast.as_mut().is_some_and(|t| !t.tick(live, &tr)) {
            toast = None;
        }
        let tooltip = if v.error == OFF_WARNING {
            "Off · Settings not saved".to_owned()
        } else if tr.warning() {
            format!("{} · Diagnostic error", v.status)
        } else {
            v.status.clone()
        };
        if (last != tooltip && retry == 0) || action == 7 || (retry > 0 && tr.now() >= retry_at) {
            if tray.update(&tooltip, action == 7) {
                if retry != 0 {
                    tr.simple("tray_recovered")
                }
                retry = 0;
            } else {
                tr.simple("tray_error");
                retry = retry.saturating_add(1);
                retry_at = tr.now() + if retry < 4 { 2000 } else { 15000 };
            }
            last = tooltip;
        }
        unsafe {
            MsgWaitForMultipleObjectsEx(
                0,
                null(),
                if toast.is_some() { 15 } else { 60 },
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
        }
    }
    platform::gate(focus::OFF, true);
    tr.quit.store(true, SeqCst);
    if let Ok((signal, true)) = ipc::instance("close-ui") {
        use std::os::windows::io::AsRawHandle;
        unsafe {
            windows_sys::Win32::System::Threading::SetEvent(signal.as_raw_handle());
        }
    }
    drop(keys);
    drop(tray);
    runtime::shutdown(&tr, [focus, observer, displays]);
    let _ = writer.join();
    // Give a connected GUI a final opportunity to observe the shutdown flag.
    std::thread::sleep(Duration::from_millis(650));
    Ok(())
}
fn main() {
    if let Some(arg) = std::env::args_os().nth(1)
        && (arg == "--analyze" || arg == "--audit-field")
    {
        if trace::replay(&common::data().join("logs"), arg == "--audit-field").is_err() {
            std::process::exit(1)
        }
        return;
    }
    if let Err(e) = run() {
        common::fault::record(common::fault::Fault::EngineInit, None);
        unsafe {
            MessageBoxW(
                null_mut(),
                ipc::wide(e).as_ptr(),
                windows_sys::w!("Lutetium"),
                MB_ICONERROR,
            );
        }
    }
}

#[cfg(test)]
mod lab;
#[cfg(test)]
mod settings_lab;

#[cfg(test)]
mod settings_transition_tests {
    use super::*;
    #[test]
    fn failed_off_is_immediate_and_warning_survives_other_failures() {
        assert!(unsaved_off(true, false, true));
        assert!(!unsaved_off(true, false, false));
        assert!(!unsaved_off(false, false, true));
        let warning = update_error("save failed", "", true);
        assert!(warning.contains("Restart may turn focus on"));
        assert_eq!(update_error("invalid", &warning, false), warning);
        assert_eq!(update_error("", &warning, false), "");
    }
}
