//! Local settings and IPC only. Never serialize application identities in reports.
use serde::{Deserialize, Serialize};
use std::path::Path;
use windows_sys::Win32::{
    Foundation::*, Storage::Packaging::Appx::*, System::Threading::*, UI::WindowsAndMessaging::*,
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Application {
    pub path: String,
    pub app_id: String,
}
impl Application {
    pub fn valid(&self) -> bool {
        Path::new(&self.path).is_absolute()
            && self.path.len() <= 32768
            && self.app_id.len() <= 512
            && !self
                .path
                .chars()
                .chain(self.app_id.chars())
                .any(|x| x.is_control() || x == '"')
    }
    pub fn matches(&self, b: &Self) -> bool {
        if !self.app_id.is_empty() && !b.app_id.is_empty() {
            self.app_id.eq_ignore_ascii_case(&b.app_id)
        } else {
            self.path.to_lowercase() == b.path.to_lowercase()
        }
    }
    pub fn name(&self) -> &str {
        Path::new(&self.path)
            .file_stem()
            .and_then(|v| v.to_str())
            .unwrap_or("Application")
    }
}
fn process(pid: u32) -> Option<Application> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut path = vec![0; 32768];
        let mut n = path.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, path.as_mut_ptr(), &mut n);
        let mut id = [0; 256];
        let mut m = id.len() as u32;
        let err = GetApplicationUserModelId(h, &mut m, id.as_mut_ptr());
        CloseHandle(h);
        if ok == 0 {
            return None;
        }
        let app_id = match err {
            ERROR_SUCCESS if m > 1 => String::from_utf16(&id[..m as usize - 1]).ok()?,
            APPMODEL_ERROR_NO_APPLICATION | APPMODEL_ERROR_NO_PACKAGE => String::new(),
            _ => return None,
        };
        Some(Application {
            path: String::from_utf16(&path[..n as usize]).ok()?,
            app_id,
        })
    }
}
pub fn class(hwnd: usize) -> String {
    let mut buf = [0; 128];
    let n = unsafe { GetClassNameW(hwnd as HWND, buf.as_mut_ptr(), 128) };
    String::from_utf16_lossy(&buf[..n as usize])
}
unsafe extern "system" fn core(h: HWND, p: LPARAM) -> i32 {
    if class(h as usize) == "Windows.UI.Core.CoreWindow" {
        let ids = unsafe { &mut *(p as *mut Vec<u32>) };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(h, &mut pid) };
        if !ids.contains(&pid) {
            ids.push(pid)
        }
    }
    1
}
pub fn identify(hwnd: usize) -> Option<Application> {
    let h = hwnd as HWND;
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(h, &mut pid) };
    let app = process(pid)?;
    if app.name().eq_ignore_ascii_case("ApplicationFrameHost") {
        let mut ids = Vec::<u32>::new();
        unsafe { EnumChildWindows(h, Some(core), (&mut ids as *mut Vec<u32>) as isize) };
        ids.retain(|v| *v != pid);
        if let [child] = ids.as_slice() {
            return process(*child);
        }
        return None;
    }
    Some(app)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn package_or_image() {
        let a = Application {
            path: r"C:\One\foo.exe".into(),
            app_id: "family!App".into(),
        };
        let mut b = Application {
            path: r"D:\Two\foo.exe".into(),
            app_id: String::new(),
        };
        assert!(!a.matches(&b));
        b.app_id = a.app_id.clone();
        assert!(a.matches(&b));
        b.app_id.clear();
        b.path = a.path.to_uppercase();
        assert!(a.matches(&b));
        assert!(process(std::process::id()).unwrap().valid());
    }
}
