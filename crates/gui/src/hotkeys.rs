use super::*;
use common::{
    Shortcut,
    apps::{Application, identify},
};
use slint::{Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{Controls::Dialogs::*, Input::KeyboardAndMouse::*},
};

fn hwnd(app: &App) -> HWND {
    if let Ok(h) = app.window().window_handle().window_handle()
        && let RawWindowHandle::Win32(w) = h.as_raw()
    {
        w.hwnd.get() as HWND
    } else {
        null_mut()
    }
}
// Reject UNC, device, relative and mapped network paths before version or icon APIs.
fn drive_root(path: &str) -> Option<String> {
    let b = path.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || !matches!(b[2], b'\\' | b'/') {
        return None;
    }
    Some(format!("{}:\\", b[0] as char))
}
fn local_path(path: &str) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    // Values returned by GetDriveTypeW for local drives.
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_CDROM: u32 = 5;
    const DRIVE_RAMDISK: u32 = 6;
    let Some(root) = drive_root(path) else {
        return false;
    };
    matches!(
        unsafe { GetDriveTypeW(ipc::wide(&root).as_ptr()) },
        DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_CDROM | DRIVE_RAMDISK
    )
}
fn icon(path: &str) -> Image {
    if !local_path(path) {
        return Image::default();
    }
    unsafe {
        let mut h = null_mut();
        ExtractIconExW(ipc::wide(path).as_ptr(), 0, &mut h, null_mut(), 1);
        if h.is_null() {
            return Image::default();
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 32,
                biHeight: -32,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = CreateCompatibleDC(null_mut());
        let mut ptr = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut ptr, null_mut(), 0);
        let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(32, 32);
        if !bitmap.is_null() {
            let old = SelectObject(dc, bitmap);
            ptr.cast::<u32>().write_bytes(0, 1024);
            DrawIconEx(dc, 0, 0, h, 32, 32, 0, null_mut(), DI_NORMAL);
            GdiFlush();
            let bytes = buffer.make_mut_bytes();
            bytes.copy_from_slice(std::slice::from_raw_parts(ptr.cast(), 4096));
            for p in bytes.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
            }
            SelectObject(dc, old);
            DeleteObject(bitmap);
        }
        DeleteDC(dc);
        DestroyIcon(h);
        Image::from_rgba8_premultiplied(buffer)
    }
}
// Prefer the localized file description, without launching or loading the EXE.
fn description(path: &str) -> Option<String> {
    if !local_path(path) {
        return None;
    }
    use windows_sys::Win32::Storage::FileSystem::*;
    unsafe {
        let file = ipc::wide(path);
        let size = GetFileVersionInfoSizeW(file.as_ptr(), null_mut());
        if size == 0 || size > 1024 * 1024 {
            return None;
        }
        let mut bytes = vec![0u8; size as usize];
        let block = bytes.as_mut_ptr().cast();
        if GetFileVersionInfoW(file.as_ptr(), 0, size, block) == 0 {
            return None;
        }
        let mut len = 0;
        let mut ptr = null_mut();
        if VerQueryValueW(block, w!("\\VarFileInfo\\Translation"), &mut ptr, &mut len) == 0
            || len < 4
        {
            return None;
        }
        let [language, codepage] = ptr.cast::<[u16; 2]>().read_unaligned();
        let key = ipc::wide(&format!(
            r"\StringFileInfo\{language:04x}{codepage:04x}\FileDescription"
        ));
        if VerQueryValueW(block, key.as_ptr(), &mut ptr, &mut len) == 0 || !(2..=256).contains(&len)
        {
            return None;
        }
        let text =
            String::from_utf16_lossy(std::slice::from_raw_parts(ptr.cast(), len as usize - 1));
        (!text.chars().any(char::is_control)).then_some(text)
    }
}
fn rows(list: &[Application]) -> ModelRc<ui::AppRow> {
    std::rc::Rc::new(slint::VecModel::from(
        list.iter()
            .map(|a| ui::AppRow {
                name: description(&a.path)
                    .unwrap_or_else(|| a.name().into())
                    .into(),
                path: a.path.as_str().into(),
                app_id: a.app_id.as_str().into(),
                icon: icon(&a.path),
            })
            .collect::<Vec<_>>(),
    ))
    .into()
}
fn application(item: ui::AppRow) -> Application {
    Application {
        path: item.path.to_string(),
        app_id: item.app_id.to_string(),
    }
}
pub fn publish(app: &App, v: &View) {
    let c = &v.settings;
    app.set_manual(c.manual);
    app.set_resume(c.resume_ms as i32);
    app.set_locked(v.locked);
    app.set_lock_key(c.shortcuts[0].label().into());
    app.set_exclude_key(c.shortcuts[1].label().into());
    app.set_warning(
        match v.available {
            [true, true] => "",
            [false, false] => "Both shortcuts are unavailable. Choose different combinations.",
            [false, true] => "Focus Lock shortcut unavailable.",
            _ => "App Exclusion shortcut unavailable.",
        }
        .into(),
    );
    if !app
        .get_excluded()
        .iter()
        .map(application)
        .eq(c.excluded.iter().cloned())
    {
        app.set_excluded(rows(&c.excluded));
    }
}
unsafe extern "system" fn collect(h: HWND, p: LPARAM) -> i32 {
    unsafe {
        if IsWindowVisible(h) != 0
            && GetWindowLongW(h, GWL_EXSTYLE) as u32 & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) == 0
            && h != GetShellWindow()
        {
            let list = &mut *(p as *mut Vec<Application>);
            if let Some(app) = identify(h as usize)
                && app.valid()
                && !list.iter().any(|a| a.matches(&app))
            {
                list.push(app)
            }
        }
    }
    1
}
fn browse(owner: HWND) -> Option<Application> {
    let mut buf = vec![0; 32768];
    let mut opts = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFile: buf.as_mut_ptr(),
        nMaxFile: buf.len() as u32,
        lpstrFilter: w!("Applications (*.exe)\0*.exe\0"),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_DONTADDTORECENT,
        ..Default::default()
    };
    if unsafe { GetOpenFileNameW(&mut opts) } == 0 {
        return None;
    }
    let path = String::from_utf16(&buf[..buf.iter().position(|v| *v == 0)?]).ok()?;
    (local_path(&path) && path.to_lowercase().ends_with(".exe")).then(|| Application {
        path,
        app_id: String::new(),
    })
}
pub fn bind(app: &App, tx: Sender<Task>) -> Timer {
    let weak = app.as_weak();
    let sender = tx.clone();
    app.on_edit_app(move |item, add| {
        if let Some(app) = weak.upgrade() {
            app.set_picking(false)
        }
        let _ = sender.send(Task::Edit(application(item), add));
    });
    let weak = app.as_weak();
    let sender = tx.clone();
    app.on_choose(move |n| {
        let Some(app) = weak.upgrade() else { return };
        app.set_recording(-1);
        if n == 0 {
            if !app.get_picking() {
                let mut apps = Vec::<Application>::new();
                unsafe {
                    EnumWindows(Some(collect), (&mut apps as *mut Vec<_>) as isize);
                }
                apps.retain(|a| {
                    !app.get_excluded()
                        .iter()
                        .any(|b| a.matches(&application(b)))
                });
                apps.sort_by_key(|a| a.name().to_lowercase());
                app.set_running(rows(&apps));
            }
            app.set_picking(!app.get_picking());
        } else if let Some(a) = browse(hwnd(&app)) {
            let _ = sender.send(Task::Edit(a, true));
        }
    });
    let weak = app.as_weak();
    let sender = tx.clone();
    app.on_capture(move |n| {
        let Some(app) = weak.upgrade() else { return };
        if n == 2 {
            let _ = sender.send(Task::Reset);
        }
        app.set_recording(if n == 2 || app.get_recording() == n {
            -1
        } else {
            n
        });
    });
    let timer = Timer::default();
    let weak = app.as_weak();
    let mut marked = false;
    let mut release = None;
    timer.start(
        TimerMode::Repeated,
        Duration::from_millis(16),
        move || unsafe {
            let Some(app) = weak.upgrade() else { return };
            let index = app.get_recording();
            if index < 0 && !marked {
                return;
            }
            let h = hwnd(&app);
            let down = |k: u16| GetAsyncKeyState(i32::from(k)) < 0;
            if index < 0
                || h.is_null()
                || GetForegroundWindow() != h
                || app.get_page() != 1
                || down(VK_ESCAPE)
            {
                app.set_recording(-1);
                if marked
                    && release.is_none_or(|t: std::time::Instant| t.elapsed().as_millis() > 250)
                {
                    RemovePropW(h, w!("LutetiumCapturing"));
                    marked = false;
                }
                return;
            }
            if !marked {
                marked = SetPropW(
                    h,
                    w!("LutetiumCapturing"),
                    std::ptr::without_provenance_mut(1),
                ) != 0;
                if !marked {
                    app.set_recording(-1);
                    return;
                }
            }
            let modifiers = (down(VK_MENU) as u32)
                | ((down(VK_CONTROL) as u32) << 1)
                | ((down(VK_SHIFT) as u32) << 2)
                | (((down(VK_LWIN) || down(VK_RWIN)) as u32) << 3);
            if modifiers & 11 != 0
                && let Some(key) = (48..=57).chain(65..=90).chain(112..=122).find(|v| down(*v))
            {
                let _ = tx.send(Task::Bind(
                    index as usize,
                    Shortcut {
                        modifiers,
                        key: key.into(),
                    },
                ));
                app.set_recording(-1);
                release = Some(std::time::Instant::now());
            }
        },
    );
    timer
}

#[cfg(test)]
mod path_tests {
    use super::*;
    #[test]
    fn only_drive_absolute_paths_can_reach_local_drive_check() {
        assert_eq!(drive_root(r"C:\Apps\app.exe").as_deref(), Some("C:\\"));
        for path in [
            r"\\server\share\app.exe",
            r"\\?\UNC\server\share\app.exe",
            r"\\.\C:\app.exe",
            r"C:app.exe",
            r"\app.exe",
            "app.exe",
        ] {
            assert!(drive_root(path).is_none(), "{path}");
            assert!(!local_path(path));
        }
    }
}
