use crate::{focus::*, platform};
use common::ipc::wide;
use std::{
    ptr::{null, null_mut},
    sync::atomic::{AtomicU32, Ordering::*},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{LibraryLoader::*, RemoteDesktop::*},
        UI::{Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
    w,
};
const CALLBACK: u32 = WM_APP + 10;
static CREATED: AtomicU32 = AtomicU32::new(0);
// The window procedure and the consumer run on the same thread. A single
// replaceable slot silently lost suspend, marker and even exit notifications.
#[derive(Default)]
struct Actions {
    queue: std::collections::VecDeque<u32>,
    lost: u64,
}
impl Actions {
    fn push(&mut self, action: u32) {
        if self.queue.len() >= 64 {
            self.lost += 1;
            if action != 4 {
                return;
            }
            self.queue.pop_back();
        }
        if action == 4 {
            self.queue.push_front(action)
        } else {
            self.queue.push_back(action)
        }
    }
}
thread_local! { static ACTIONS:std::cell::RefCell<Actions>=Default::default(); }
pub fn next() -> (u32, u64) {
    ACTIONS.with_borrow_mut(|q| {
        (
            q.queue.pop_front().unwrap_or(0),
            std::mem::take(&mut q.lost),
        )
    })
}
unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let action = match m {
        WM_HOTKEY if w == 10 => 5,
        WM_CLOSE | WM_ENDSESSION if m == WM_CLOSE || w != 0 => 4,
        CALLBACK => match l as u32 & 0xffff {
            NIN_SELECT | 0x401 => 1,
            WM_CONTEXTMENU => 6,
            _ => 0,
        },
        WM_WTSSESSION_CHANGE => {
            match w as u32 {
                WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => {
                    platform::gate(DESKTOP, true)
                }
                WTS_SESSION_UNLOCK | WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT => {
                    platform::gate(DESKTOP, false)
                }
                _ => {}
            }
            8
        }
        WM_POWERBROADCAST => match w as u32 {
            PBT_APMSUSPEND => {
                platform::gate(SLEEP, true);
                9
            }
            PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMECRITICAL | PBT_APMRESUMESUSPEND => {
                crate::protection::WAKE.fetch_add(1, SeqCst);
                crate::displays::invalidate();
                platform::gate(SLEEP, false);
                10
            }
            _ => 0,
        },
        WM_DISPLAYCHANGE | WM_DEVICECHANGE if m == WM_DISPLAYCHANGE || w == 7 => {
            crate::displays::invalidate();
            return unsafe { DefWindowProcW(h, m, w, l) };
        }
        _ if m != 0 && m == CREATED.load(Relaxed) => 7,
        _ => return unsafe { DefWindowProcW(h, m, w, l) },
    };
    if action != 0 {
        ACTIONS.with_borrow_mut(|q| q.push(action));
    }
    0
}
fn icon(color: [u8; 4]) -> HICON {
    let mut rgba = [0u8; 32 * 32 * 4];
    let mut mask = [0xff; 128];
    for y in 0..32 {
        for x in 0..32 {
            let i = y * 32 + x;
            let r = (x as i32 * 2 - 31).pow(2) + (y as i32 * 2 - 31).pow(2);
            if r < 900 {
                mask[i / 8] &= !(128 >> (i % 8));
                let ink = (9..14).contains(&x) && (7..24).contains(&y)
                    || (10..23).contains(&x) && (20..24).contains(&y);
                rgba[i * 4..i * 4 + 4].copy_from_slice(if ink {
                    &[25, 22, 18, 255]
                } else {
                    &color
                });
            }
        }
    }
    unsafe { CreateIcon(null_mut(), 32, 32, 1, 32, mask.as_ptr(), rgba.as_ptr()) }
}
pub struct Tray {
    pub h: HWND,
    icons: [HICON; 3],
    pub marker: bool,
    pub notifications: bool,
    added: bool,
}
impl Tray {
    pub fn new() -> Result<Self, &'static str> {
        unsafe {
            CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Relaxed);
            let name = w!("LutetiumBackground");
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance,
                lpszClassName: name,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err("Window registration failed");
            }
            let h = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                name,
                w!("Lutetium"),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if h.is_null() {
                return Err("Tray window creation failed");
            }
            let notifications = WTSRegisterSessionNotification(h, NOTIFY_FOR_THIS_SESSION) != 0;
            let marker =
                RegisterHotKey(h, 10, MOD_WIN | MOD_ALT | MOD_NOREPEAT, VK_F10 as u32) != 0;
            Ok(Self {
                h,
                icons: [
                    icon([112, 100, 255, 255]),
                    icon([98, 211, 255, 255]),
                    icon([166, 226, 79, 255]),
                ],
                marker,
                notifications,
                added: false,
            })
        }
    }
    fn info(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.h,
            uID: 1,
            ..Default::default()
        }
    }
    pub fn update(&mut self, status: &str, restart: bool) -> bool {
        if restart {
            self.added = false
        }
        let mut d = self.info();
        d.uFlags = NIF_TIP | NIF_MESSAGE | NIF_ICON | NIF_SHOWTIP;
        d.uCallbackMessage = CALLBACK;
        d.hIcon = self.icons[match status {
            "On" => 2,
            "Off" => 0,
            _ => 1,
        }];
        for (dst, src) in d
            .szTip
            .iter_mut()
            .zip(wide(&format!("Lutetium · {status}")))
        {
            *dst = src;
        }
        unsafe {
            if Shell_NotifyIconW(if self.added { NIM_MODIFY } else { NIM_ADD }, &d) == 0
                && (self.added || Shell_NotifyIconW(NIM_MODIFY, &d) == 0)
            {
                self.added = false;
                return false;
            }
            if !self.added {
                d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                if Shell_NotifyIconW(NIM_SETVERSION, &d) == 0 {
                    return false;
                }
            }
        }
        self.added = true;
        true
    }
    pub fn menu(&self, on: bool) -> u32 {
        platform::gate(MENU, true);
        let choice = unsafe {
            let menu = CreatePopupMenu();
            AppendMenuW(menu, MF_STRING, 1, w!("Open Lutetium"));
            AppendMenuW(
                menu,
                MF_STRING | if on { MF_CHECKED } else { 0 },
                2,
                w!("Enable Window Focus"),
            );
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, 3, w!("Capture diagnostic report"));
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, 4, w!("Exit"));
            let mut p = POINT::default();
            GetCursorPos(&mut p);
            SetForegroundWindow(self.h);
            let action = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                p.x,
                p.y,
                0,
                self.h,
                null(),
            );
            DestroyMenu(menu);
            PostMessageW(self.h, WM_NULL, 0, 0);
            action
        };
        platform::gate(MENU, false);
        choice as u32
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &self.info());
            UnregisterHotKey(self.h, 10);
            WTSUnRegisterSessionNotification(self.h);
            DestroyWindow(self.h);
            for h in self.icons {
                DestroyIcon(h);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notifications_preserve_order_and_prioritize_exit() {
        let mut q = Actions::default();
        for v in [9, 10, 5] {
            q.push(v)
        }
        assert_eq!(q.queue, [9, 10, 5]);
        for _ in 0..64 {
            q.push(5)
        }
        q.push(4);
        assert_eq!(q.queue.len(), 64);
        assert_eq!(q.queue.pop_front(), Some(4));
        assert_eq!(q.lost, 4);
    }
}
