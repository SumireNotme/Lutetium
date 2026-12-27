//! Observer-thread evidence only. Does not read the worker, policy, gate,
//! guard classifier, target eligibility or foreground history.
use super::*;
use platform::Window;
use std::{cell::RefCell, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::HWND,
    System::SystemInformation::GetTickCount64,
    UI::{Accessibility::*, WindowsAndMessaging::*},
};
thread_local! { static SINK:RefCell<Option<Trace>>=const{RefCell::new(None)}; }

unsafe extern "system" fn event(
    _: HWINEVENTHOOK,
    kind: u32,
    h: HWND,
    _: i32,
    _: i32,
    _: u32,
    stamp: u32,
) {
    let name = match kind {
        EVENT_SYSTEM_FOREGROUND => "os_foreground",
        EVENT_SYSTEM_SWITCHSTART => "os_switch_start",
        EVENT_SYSTEM_SWITCHEND => "os_switch_end",
        _ => return,
    };
    let age = (unsafe { GetTickCount64() } as u32).wrapping_sub(stamp);
    let id = Window::from(h).id();
    SINK.with_borrow(|slot| {
        if let Some(tr) = slot {
            tr.log(name, Sample::default(), id, u64::from(age))
        }
    });
}
pub(super) struct Witness {
    hooks: [HWINEVENTHOOK; 2],
    last: Option<Sample>,
    due: u64,
}
impl Witness {
    pub fn install(tr: &Trace) -> Self {
        SINK.set(Some(tr.clone()));
        let mut hooks = [null_mut(); 2];
        for (i, (lo, hi)) in [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_SWITCHSTART, EVENT_SYSTEM_SWITCHEND),
        ]
        .into_iter()
        .enumerate()
        {
            hooks[i] = unsafe {
                SetWinEventHook(lo, hi, null_mut(), Some(event), 0, 0, WINEVENT_OUTOFCONTEXT)
            };
        }
        let status = u64::from(!hooks[0].is_null()) | (u64::from(!hooks[1].is_null()) << 1);
        tr.log("os_hooks", Sample::default(), 0, status);
        Self {
            hooks,
            last: None,
            due: 0,
        }
    }
    pub fn read(&mut self, tr: &Trace) {
        use windows_sys::Win32::Foundation::POINT;
        let mut p = POINT::default();
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let mut s = Sample::default();
        unsafe {
            if GetGUIThreadInfo(0, &mut gui) != 0 {
                s.fg = Window::from(gui.hwndActive).id();
                if !gui.hwndCapture.is_null() {
                    s.blockers |= CAPTURE
                }
                if !gui.hwndMoveSize.is_null() || gui.flags & GUI_INMOVESIZE != 0 {
                    s.blockers |= MOVE
                }
                if !gui.hwndMenuOwner.is_null()
                    || gui.flags & (GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE) != 0
                {
                    s.blockers |= MENU
                }
            } else {
                s.blockers |= UNAVAILABLE
            }
            if GetPhysicalCursorPos(&mut p) != 0 {
                s.target = Window::from(GetAncestor(WindowFromPhysicalPoint(p), GA_ROOT)).id();
            } else {
                s.blockers |= DESKTOP
            }
        }
        if self.last != Some(s) || tr.now() >= self.due {
            tr.log("os_sample", s, 0, 0);
            self.last = Some(s);
            self.due = tr.now() + 500;
        }
    }
}
impl Drop for Witness {
    fn drop(&mut self) {
        for h in self.hooks {
            if !h.is_null() {
                unsafe {
                    UnhookWinEvent(h);
                }
            }
        }
        SINK.set(None);
    }
}
