//! Passive per-pixel alpha surface owned by the engine's message thread.
use common::ipc::wide;
use std::{
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    w,
};

struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    size: SIZE,
    pos: POINT,
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}
impl Surface {
    fn render(monitor: HMONITOR, title: &str, status: &str) -> Option<Self> {
        unsafe {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                return None;
            }
            let r = info.rcWork;
            let (mut dpi, mut y) = (96, 96);
            if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut y) < 0 {
                dpi = 96
            }
            let scale = (dpi as f32 / 96.)
                .min((r.right - r.left) as f32 / 320.)
                .min((r.bottom - r.top) as f32 / 120.);
            if scale <= 0. {
                return None;
            }
            let px = |v: f32| (scale * v).round() as i32;
            let (cx, cy) = (px(304.), px(84.));
            let pos = POINT {
                x: r.left + (r.right - r.left - cx) / 2,
                y: r.bottom - cy - px(20.),
            };
            let header = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: cx,
                biHeight: -cy,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            };
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(
                dc,
                &BITMAPINFO {
                    bmiHeader: header,
                    ..Default::default()
                },
                DIB_RGB_COLORS,
                &mut bits,
                null_mut(),
                0,
            );
            if bitmap.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bitmap);
            let surface = Self {
                dc,
                bitmap,
                old,
                size: SIZE { cx, cy },
                pos,
            };
            let n = (cx * cy) as usize;
            bits.cast::<u32>().write_bytes(0, n);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, 0xffffff);
            let icon = if title.contains("unlocked") {
                "\u{e785}"
            } else if title.starts_with("Focus") {
                "\u{e72e}"
            } else {
                "\u{e737}"
            };
            for (text, x, y, size, weight, font) in [
                (icon, 27., 29., 21., 400, w!("Segoe Fluent Icons")),
                (title, 63., 19., 15., 600, w!("Segoe UI")),
                (status, 63., 41., 13., 400, w!("Segoe UI")),
            ] {
                let f = CreateFontW(
                    -px(size),
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    ANTIALIASED_QUALITY.into(),
                    0,
                    font,
                );
                let prev = SelectObject(dc, f);
                let mut rect = RECT {
                    left: px(x),
                    top: px(y),
                    right: cx - px(24.),
                    bottom: cy,
                };
                DrawTextW(
                    dc,
                    wide(text).as_ptr(),
                    -1,
                    &mut rect,
                    DT_NOPREFIX | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                SelectObject(dc, prev);
                DeleteObject(f);
            }
            GdiFlush();
            let active = status == "On" || status.starts_with("On ·");
            for (i, p) in std::slice::from_raw_parts_mut(bits.cast::<u32>(), n)
                .iter_mut()
                .enumerate()
            {
                let x = (i as i32 % cx) as f32 / scale;
                let y = (i as i32 / cx) as f32 / scale;
                let distance = |x: f32, y: f32| {
                    ((x - 152.).abs() - 129.)
                        .max(0.)
                        .hypot(((y - 40.).abs() - 19.).max(0.))
                        - 12.
                };
                let d = distance(x, y);
                let ink = (*p & 255) as f32 / 255.;
                let edge = (0.5 - d * scale).clamp(0., 1.);
                let shadow = 68. * (-distance(x, y - 3.).max(0.) / 3.).exp();
                let alpha = shadow * (1. - edge) + (236. + 19. * ink) * edge;
                let tint = if x < 56. && active {
                    [104., 227., 168.]
                } else if x < 56. {
                    [255., 193., 99.]
                } else if y > 40. {
                    [196., 200., 208.]
                } else {
                    [255.; 3]
                };
                let mut color = (alpha as u32) << 24;
                for (shift, base, t) in [(16, 33., tint[0]), (8, 35., tint[1]), (0, 40., tint[2])] {
                    let bg = if d > -1. { 72. } else { base };
                    color |= (((bg * (1. - ink) + t * ink) * edge * alpha / 255.) as u32) << shift;
                }
                *p = color;
            }
            Some(surface)
        }
    }
}
pub struct Toast {
    h: HWND,
    start: Instant,
    monitor: HMONITOR,
    title: &'static str,
    status: String,
    surface: Option<Surface>,
}
impl Toast {
    pub fn show(fg: HWND, title: &'static str) -> Option<Self> {
        unsafe {
            let h = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST,
                w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            if h.is_null() {
                return None;
            }
            Some(Self {
                h,
                start: Instant::now(),
                monitor: MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST),
                title,
                status: String::new(),
                surface: None,
            })
        }
    }
    pub fn tick(&mut self, status: &str, tr: &crate::trace::Trace) -> bool {
        let first = self.surface.is_none();
        let ok = self.draw(status);
        if first || (!ok && self.start.elapsed().as_millis() < 1500) {
            tr.log(
                if ok { "osd_shown" } else { "osd_failed" },
                Default::default(),
                crate::platform::Window::from(self.h).id(),
                0,
            );
        }
        ok
    }
    fn draw(&mut self, status: &str) -> bool {
        let t = self.start.elapsed().as_millis() as f32;
        if t >= 1500. {
            return false;
        }
        if self.status != status || self.surface.is_none() {
            self.surface = Surface::render(self.monitor, self.title, status);
            self.status = status.into();
        }
        let Some(s) = &self.surface else { return false };
        let a = (t / 130.).min((1500. - t) / 200.).clamp(0., 1.);
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (a * a * (3. - 2. * a) * 255.) as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            if UpdateLayeredWindow(
                self.h,
                null_mut(),
                &s.pos,
                &s.size,
                s.dc,
                &POINT::default(),
                0,
                &blend,
                ULW_ALPHA,
            ) == 0
            {
                return false;
            }
            ShowWindow(self.h, SW_SHOWNOACTIVATE);
        }
        true
    }
}
impl Drop for Toast {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Brief visible passive overlay on the local desktop"]
    fn passive() {
        unsafe {
            let fg = GetForegroundWindow();
            assert!(!fg.is_null());
            let mut toast = Toast::show(fg, "Focus unlocked.").unwrap();
            for status in ["Focus locked", "App excluded", "On"] {
                std::thread::sleep(std::time::Duration::from_millis(100));
                assert!(toast.draw(status));
                assert_eq!(GetForegroundWindow(), fg);
                let s = toast.surface.as_ref().unwrap();
                assert_ne!(
                    WindowFromPoint(POINT {
                        x: s.pos.x + s.size.cx / 2,
                        y: s.pos.y + s.size.cy / 2
                    }),
                    toast.h
                );
            }
        }
    }
}
