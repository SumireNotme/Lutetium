#![windows_subsystem = "windows"]
mod hotkeys;
mod ui;
use common::{
    Command, Mode, View,
    fault::{Fault, record},
    ipc,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{ComponentHandle, Timer, TimerMode};
use std::{
    os::windows::{ffi::OsStrExt, io::AsRawHandle},
    process,
    ptr::{null, null_mut},
    sync::mpsc::*,
    time::Duration,
};
use ui::App;
use windows_sys::{
    Win32::{
        System::Threading::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    w,
};
enum Task {
    Edit(common::apps::Application, bool),
    Bind(usize, common::Shortcut),
    Reset,
    Change(i32, i32),
    Display(String, i32),
    Connect,
    Report,
}
fn launch_error(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound => {
            "Missing lutetium-engine.exe. Check antivirus history and the original ZIP.".into()
        }
        std::io::ErrorKind::PermissionDenied => {
            "Engine launch denied. Check permissions and antivirus history.".into()
        }
        _ => format!(
            "Engine launch failed (Windows {}). Check the package and antivirus history.",
            error.raw_os_error().unwrap_or_default()
        ),
    }
}
const EXITED: &str = "Engine exited. Check for another copy and review antivirus history.";
fn start() -> Result<process::Child, String> {
    process::Command::new(common::home().join("lutetium-engine.exe"))
        .current_dir(common::home())
        .spawn()
        .map_err(|e| {
            record(Fault::Launch, e.raw_os_error());
            launch_error(&e)
        })
}
// The Run entry goes through the GUI executable so a missing engine is
// visible even at sign-in. No settings are written by this launcher.
fn startup() -> Result<(), String> {
    if ipc::request(&Command::State).is_ok() {
        return Ok(());
    }
    let mut child = start()?;
    let since = std::time::Instant::now();
    while since.elapsed() < Duration::from_secs(8) {
        std::thread::sleep(Duration::from_millis(150));
        if ipc::request(&Command::State).is_ok() {
            return Ok(());
        }
        if let Ok(Some(status)) = child.try_wait() {
            if ipc::request(&Command::State).is_ok() {
                return Ok(());
            }
            record(Fault::EarlyExit, status.code());
            return Err(EXITED.into());
        }
    }
    record(Fault::StartupTimeout, None);
    Err("Engine did not respond. Open Lutetium to check its status.".into())
}
fn publish(app: &App, v: &View) {
    let c = &v.settings;
    use slint::Model;
    let rows = v
        .monitors
        .iter()
        .map(|d| {
            let detail = match (d.primary, d.mirrored) {
                (true, true) => "Main display · Mirrored",
                (false, true) => "Mirrored",
                (true, false) => "Main display",
                _ => "",
            };
            ui::DisplayRow {
                key: d.key.as_str().into(),
                name: d.name.as_str().into(),
                detail: detail.into(),
                mode: c.monitors.get(&d.key).copied().unwrap_or_default() as i32,
            }
        })
        .collect::<Vec<_>>();
    if !v.error.is_empty() || !app.get_displays().iter().eq(rows.iter().cloned()) {
        app.set_displays(std::rc::Rc::new(slint::VecModel::from(rows)).into());
    }
    hotkeys::publish(app, v);
    app.set_on(c.enabled);
    app.set_delay(c.delay_ms as i32);
    app.set_pause(c.pause_ctrl);
    app.set_startup(c.start_with_windows);
    app.set_trace(c.full_trace);
    app.set_theme(match c.theme.as_str() {
        "light" => 1,
        "dark" => 2,
        _ => 0,
    });
    app.set_marker(v.marker);
    app.set_status(v.status.as_str().into());
    app.set_diagnostics(v.diagnostics.as_str().into());
    let problem =
        if !v.error.is_empty() || v.diagnostics == "Ready" || v.diagnostics.starts_with("Saved ") {
            &v.error
        } else {
            &v.diagnostics
        };
    app.set_problem(problem.as_str().into());
}
fn client(rx: Receiver<Task>, events: Sender<(Option<View>, Option<String>)>) {
    let mut previous: Option<View> = None;
    let mut child: Option<process::Child> = None;
    let mut launch_error: Option<String> = None;
    let mut interval = 100;
    let mut first = true;
    loop {
        let task = if first {
            first = false;
            Some(Task::Connect)
        } else {
            match rx.recv_timeout(Duration::from_millis(interval)) {
                Ok(t) => Some(t),
                Err(RecvTimeoutError::Disconnected) => break,
                _ => None,
            }
        };
        let mut force = task.is_some();
        let cmd = match task {
            Some(t @ (Task::Edit(..) | Task::Bind(..) | Task::Reset)) if previous.is_some() => {
                let v = previous.as_ref().unwrap();
                let mut settings = v.settings.clone();
                match t {
                    Task::Edit(a, true) => {
                        if settings.excluded.iter().any(|b| b.matches(&a)) {
                            let mut message = v.clone();
                            message.error = "Application already excluded.".into();
                            let _ = events.send((Some(message), None));
                            continue;
                        }
                        settings.excluded.push(a);
                    }
                    Task::Edit(a, false) => settings.excluded.retain(|b| b != &a),
                    Task::Reset => settings.shortcuts = common::defaults(),
                    Task::Bind(i, k) => settings.shortcuts[i] = k,
                    _ => unreachable!(),
                }
                Command::Apply {
                    revision: v.revision,
                    settings,
                }
            }
            Some(Task::Change(field, n)) if previous.is_some() => {
                let v = previous.as_ref().unwrap();
                let mut c = v.settings.clone();
                match field {
                    0 => c.enabled = n != 0,
                    1 => c.delay_ms = n as u32,
                    2 => c.pause_ctrl = n != 0,
                    3 => c.start_with_windows = n != 0,
                    4 => {
                        c.theme = match n {
                            1 => "light",
                            2 => "dark",
                            _ => "system",
                        }
                        .into()
                    }
                    5 => c.full_trace = n != 0,
                    6 => c.manual = n != 0,
                    7 => c.resume_ms = n as u32,
                    _ => continue,
                }
                Command::Apply {
                    revision: v.revision,
                    settings: c,
                }
            }
            Some(Task::Display(key, n)) if previous.is_some() => {
                let v = previous.as_ref().unwrap();
                let mut settings = v.settings.clone();
                if v.monitors.iter().any(|d| d.key == key) {
                    match n {
                        1 => {
                            settings.monitors.insert(key, Mode::RestoreOnEntry);
                        }
                        2 => {
                            settings.monitors.insert(key, Mode::Disabled);
                        }
                        _ => {
                            settings.monitors.remove(&key);
                        }
                    }
                    Command::Apply {
                        revision: v.revision,
                        settings,
                    }
                } else {
                    Command::State
                }
            }
            Some(Task::Report) => Command::Report,
            Some(Task::Connect) => {
                if ipc::request(&Command::State).is_err() {
                    if child
                        .as_mut()
                        .is_some_and(|p| p.try_wait().ok().flatten().is_some())
                    {
                        child = None;
                    }
                    if child.is_none() {
                        match start() {
                            Ok(p) => {
                                child = Some(p);
                                launch_error = None;
                            }
                            Err(e) => launch_error = Some(e),
                        }
                    }
                }
                Command::State
            }
            _ => Command::State,
        };
        let mut next = ipc::request(&cmd).ok();
        if next.is_none() && previous.is_some() {
            std::thread::sleep(Duration::from_millis(100));
            next = ipc::request(&Command::State).ok();
            force = true;
        }
        if next.is_some() {
            launch_error = None;
        }
        interval = if next.is_some() { 350 } else { 850 };
        if next.is_none()
            && let Some(status) = child.as_mut().and_then(|p| p.try_wait().ok().flatten())
        {
            record(Fault::EarlyExit, status.code());
            child = None;
            force = true;
            launch_error = Some(EXITED.into());
        }
        if (force || previous != next) && events.send((next.clone(), launch_error.clone())).is_err()
        {
            break;
        }
        previous = next;
    }
}
fn decorate(app: &App, dark: bool) {
    use windows_sys::Win32::{Graphics::Dwm::*, System::LibraryLoader::GetModuleHandleW};
    if let Ok(handle) = app.window().window_handle().window_handle()
        && let RawWindowHandle::Win32(win) = handle.as_raw()
    {
        let hwnd = win.hwnd.get() as *mut _;
        let flag = i32::from(dark);
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                (&flag as *const i32).cast(),
                4,
            );
            let icon = LoadIconW(GetModuleHandleW(null()), std::ptr::without_provenance(1));
            if !icon.is_null() {
                SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, icon as isize);
                SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
            }
        }
    }
}
fn restore(app: &App) {
    app.window().set_minimized(false);
    if let Ok(handle) = app.window().window_handle().window_handle()
        && let RawWindowHandle::Win32(win) = handle.as_raw()
    {
        let hwnd = win.hwnd.get() as *mut _;
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }
    }
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args_os().nth(1).is_some_and(|s| s == "--startup") {
        return startup().map_err(Into::into);
    }
    let (signal, exists) = ipc::instance("gui")?;
    if exists {
        unsafe {
            SetEvent(signal.as_raw_handle());
        }
        return Ok(());
    }
    let (app_exit, _) = ipc::instance("close-ui")?;
    let app = App::new()?;
    app.set_version(env!("CARGO_PKG_VERSION").into());
    let (tx, rx) = channel();
    let (events, inbox) = channel();
    let _capture = hotkeys::bind(&app, tx.clone());
    let t = tx.clone();
    app.on_apply(move |field, n| {
        let _ = t.send(Task::Change(field, n));
    });
    let t = tx.clone();
    app.on_display_mode(move |key, n| {
        let _ = t.send(Task::Display(key.to_string(), n));
    });
    app.on_action(move |action| match action {
        0 => {
            let _ = tx.send(Task::Connect);
        }
        1 => {
            let _ = tx.send(Task::Report);
        }
        2..=4 => {
            let path = match action {
                2 => common::data().join("logs/field-020"),
                3 => common::home().join("LICENSE.txt"),
                _ => common::home().join("THIRD-PARTY.txt"),
            };
            let path: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            unsafe {
                ShellExecuteW(
                    null_mut(),
                    w!("open"),
                    path.as_ptr(),
                    null(),
                    null(),
                    SW_SHOWNORMAL,
                );
            }
        }
        _ => {}
    });
    let weak = app.as_weak();
    std::thread::spawn(move || client(rx, events));
    let timer = Timer::default();
    let mut dark = None;
    timer.start(TimerMode::Repeated, Duration::from_millis(60), move || {
        let Some(app) = weak.upgrade() else { return };
        if dark != Some(app.get_dark()) {
            dark = Some(app.get_dark());
            decorate(&app, app.get_dark());
        }
        if unsafe { WaitForSingleObject(app_exit.as_raw_handle(), 0) } == 0 {
            let _ = slint::quit_event_loop();
            return;
        }
        if unsafe { WaitForSingleObject(signal.as_raw_handle(), 0) } == 0 {
            restore(&app);
        }
        for (view, launch_error) in inbox.try_iter() {
            app.set_online(view.is_some());
            if view.is_none() {
                app.set_problem(launch_error.unwrap_or_else(|| "Engine unavailable. Check for another running copy or select Reconnect.".into()).into());
            }
            if let Some(v) = view {
                if v.stopping {
                    let _ = slint::quit_event_loop();
                    break;
                }
                publish(&app, &v);
            }
        }
    });
    app.run()?;
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        unsafe {
            MessageBoxW(
                null_mut(),
                ipc::wide(&e.to_string()).as_ptr(),
                w!("Lutetium"),
                MB_ICONERROR,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actionable_start_errors() {
        let message = |code| launch_error(&std::io::Error::from_raw_os_error(code));
        assert!(message(2).contains("Missing"));
        assert!(message(5).contains("denied"));
        assert!(message(193).contains("193"));
    }
}
