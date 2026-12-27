//! Discovery runs away from both input loops. No persistent ID enters a sample.
use crate::{platform, runtime::Shared, trace::Trace};
use common::{Mode, Monitor, Settings};
use std::{
    hash::{BuildHasher, RandomState},
    ptr::{null, null_mut},
    sync::{
        LazyLock, RwLock,
        atomic::{AtomicU64, Ordering::*},
    },
    time::Duration,
};
use windows_sys::{
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, Display::*},
        Foundation::*,
        Graphics::Gdi::*,
        System::Registry::*,
    },
    w,
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Screen {
    handle: usize,
    bounds: [i32; 4],
    monitor: Monitor,
    port: String,
}
static SCREENS: RwLock<Vec<Screen>> = RwLock::new(Vec::new());
// A refreshed table after resume can be identical. Invalidate remembered
// monitor handles only if their mapping actually changed.
pub static MAPPING: AtomicU64 = AtomicU64::new(1);
static REQUEST: AtomicU64 = AtomicU64::new(1);
static READY: AtomicU64 = AtomicU64::new(0);
static SESSION: LazyLock<RandomState> = LazyLock::new(RandomState::new);

pub fn invalidate() {
    REQUEST.fetch_add(1, SeqCst);
    platform::invalidate();
}

pub fn of_window(hwnd: HWND) -> Option<u64> {
    let h = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) } as usize;
    (h != 0 && READY.load(SeqCst) == REQUEST.load(SeqCst)).then(|| SESSION.hash_one(h).max(1))
}

pub fn at(pt: POINT, cfg: &Settings) -> Option<(u64, Mode)> {
    lookup(pt, cfg, false)
}
pub fn lookup(pt: POINT, cfg: &Settings, observer: bool) -> Option<(u64, Mode)> {
    let h = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONULL) } as usize;
    let list = if observer {
        SCREENS.try_read().ok()?
    } else {
        SCREENS.read().unwrap()
    };
    if h == 0 || READY.load(SeqCst) != REQUEST.load(SeqCst) {
        return None;
    }
    let mode = list
        .iter()
        .filter(|d| d.handle == h && d.contains(pt))
        .map(|d| {
            cfg.monitors
                .get(&d.monitor.key)
                .copied()
                .unwrap_or_default()
        })
        .max()?;
    Some((SESSION.hash_one(h).max(1), mode))
}

// No locking, registry access or configuration queries inside an input link.
pub fn still_on(pt: POINT, monitor: u64) -> bool {
    let h = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONULL) } as usize;
    h != 0 && READY.load(SeqCst) == REQUEST.load(SeqCst) && SESSION.hash_one(h).max(1) == monitor
}
impl Screen {
    fn contains(&self, pt: POINT) -> bool {
        let [l, t, r, b] = self.bounds;
        (l..r).contains(&pt.x) && (t..b).contains(&pt.y)
    }
}

pub fn start(tr: Trace, view: Shared) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut next = 0;
        while !tr.quit.load(Acquire) {
            let request = REQUEST.load(SeqCst);
            if request != READY.load(SeqCst) || tr.now() >= next {
                let mut found = discover().unwrap_or_default();
                // A port override chosen while two serials collided also
                // applies when only one of those displays remains connected.
                {
                    let settings = tr.cfg.lock().unwrap();
                    for d in &mut found {
                        if settings.monitors.contains_key(&d.port) {
                            d.monitor.key = d.port.clone();
                        }
                    }
                }
                if request != REQUEST.load(SeqCst) {
                    continue;
                }
                next = tr.now() + if found.is_empty() { 1000 } else { 10000 };
                let mut screens = SCREENS.write().unwrap();
                if *screens != found || request != READY.load(SeqCst) {
                    platform::invalidate();
                    view.lock().unwrap().monitors =
                        found.iter().map(|s| s.monitor.clone()).collect();
                    if *screens != found {
                        MAPPING.fetch_add(1, SeqCst);
                    }
                    *screens = found;
                    READY.store(request, SeqCst);
                    tr.log("topology", Default::default(), 0, screens.len() as u64);
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    })
}

fn text(buf: &[u16]) -> String {
    String::from_utf16_lossy(&buf[..buf.iter().position(|v| *v == 0).unwrap_or(buf.len())])
        .trim()
        .to_owned()
}

// Fixed FNV-1a, for persistent lookup only. Never used as a trace pseudonym.
fn key(bytes: &[u8]) -> String {
    let hash = bytes.iter().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    });
    format!("{hash:016x}")
}
fn serial_key(edid: &[u8]) -> Option<String> {
    let block = edid.get(..128)?;
    if block[..8] != [0, 255, 255, 255, 255, 255, 255, 0]
        || block.iter().copied().fold(0u8, u8::wrapping_add) != 0
    {
        return None;
    }
    let mut identity = block[8..12].to_vec();
    for d in block[54..126].as_chunks::<18>().0 {
        if d[..5] == [0, 0, 0, 0xff, 0] {
            let s = std::str::from_utf8(&d[5..])
                .ok()?
                .trim_matches([' ', '\n', '\r', '\0']);
            if s.bytes().any(|b| b.is_ascii_alphanumeric() && b != b'0') {
                identity.extend_from_slice(s.as_bytes());
                return Some(key(&identity));
            }
        }
    }
    let number = &block[12..16];
    if number != [0; 4] && number != [255; 4] {
        identity.extend_from_slice(number);
        return Some(key(&identity));
    }
    None
}

fn hardware_key(path: &[u16; 128]) -> Option<String> {
    if !path.contains(&0) {
        return None;
    }
    unsafe {
        let set = SetupDiCreateDeviceInfoList(null(), null_mut());
        if set == -1 {
            return None;
        }
        let mut iface = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        let mut dev = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        let mut size = 0;
        // The size query also fills dev, per SetupDiGetDeviceInterfaceDetailW.
        let reg = if SetupDiOpenDeviceInterfaceW(set, path.as_ptr(), 0, &mut iface) != 0
            && SetupDiGetDeviceInterfaceDetailW(set, &iface, null_mut(), 0, &mut size, &mut dev)
                == 0
            && GetLastError() == ERROR_INSUFFICIENT_BUFFER
        {
            SetupDiOpenDevRegKey(set, &dev, DICS_FLAG_GLOBAL, 0, DIREG_DEV, KEY_QUERY_VALUE)
        } else {
            INVALID_HANDLE_VALUE
        };
        SetupDiDestroyDeviceInfoList(set);
        if reg == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut data = [0u8; 4096];
        let mut len = data.len() as u32;
        let result = RegGetValueW(
            reg,
            null(),
            w!("EDID"),
            RRF_RT_REG_BINARY,
            null_mut(),
            data.as_mut_ptr().cast(),
            &mut len,
        );
        RegCloseKey(reg);
        if result != ERROR_SUCCESS {
            return None;
        }
        serial_key(data.get(..len as usize)?)
    }
}

fn discover() -> Option<Vec<Screen>> {
    for _ in 0..3 {
        let (mut n, mut m) = (0, 0);
        unsafe {
            if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut n, &mut m) != ERROR_SUCCESS
                || n == 0
                || n > 128
                || m > 512
            {
                return None;
            }
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); n as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); m as usize];
            match QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut n,
                paths.as_mut_ptr(),
                &mut m,
                modes.as_mut_ptr(),
                null_mut(),
            ) {
                ERROR_INSUFFICIENT_BUFFER => continue,
                ERROR_SUCCESS if n <= 64 => (),
                _ => return None,
            }
            let mut screens = Vec::new();
            for p in &paths[..n as usize] {
                let src = p.sourceInfo;
                let dst = p.targetInfo;
                let info = modes[..m as usize].get(src.Anonymous.modeInfoIdx as usize)?;
                if info.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
                    return None;
                }
                let pos = info.Anonymous.sourceMode.position;
                let h = MonitorFromPoint(POINT { x: pos.x, y: pos.y }, MONITOR_DEFAULTTONULL);
                let mut mi = MONITORINFOEXW::default();
                mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
                let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                    header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                        r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                        size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                        adapterId: src.adapterId,
                        id: src.id,
                    },
                    ..Default::default()
                };
                let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                    header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                        r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                        size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                        adapterId: dst.adapterId,
                        id: dst.id,
                    },
                    ..Default::default()
                };
                if h.is_null()
                    || GetMonitorInfoW(h, &mut mi.monitorInfo) == 0
                    || DisplayConfigGetDeviceInfo(&mut source.header) != 0
                    || text(&source.viewGdiDeviceName) != text(&mi.szDevice)
                    || DisplayConfigGetDeviceInfo(&mut target.header) != 0
                {
                    return None;
                }
                let path = text(&target.monitorDevicePath);
                if path.is_empty() {
                    return None;
                }
                let port = key(path.to_ascii_uppercase().as_bytes());
                let id = hardware_key(&target.monitorDevicePath).unwrap_or_else(|| port.clone());
                let mut name = text(&target.monitorFriendlyDeviceName);
                if name.is_empty() {
                    name = "Display".into();
                } else if !name.contains(' ') {
                    let code = target.edidManufactureId.swap_bytes();
                    let vendor: String = [10, 5, 0]
                        .into_iter()
                        .map(|n| char::from(b'@' + ((code >> n) & 31) as u8))
                        .collect();
                    if vendor.bytes().all(|b| b.is_ascii_uppercase()) && !name.starts_with(&vendor)
                    {
                        name = format!("{vendor} {name}");
                    }
                }
                let r = mi.monitorInfo.rcMonitor;
                screens.push(Screen {
                    handle: h as usize,
                    bounds: [r.left, r.top, r.right, r.bottom],
                    port,
                    monitor: Monitor {
                        key: id,
                        name,
                        primary: mi.monitorInfo.dwFlags & 1 != 0,
                        mirrored: false,
                    },
                });
            }
            return resolve(screens);
        }
    }
    None
}

fn resolve(mut screens: Vec<Screen>) -> Option<Vec<Screen>> {
    screens.sort_by_key(|s| (!s.monitor.primary, s.bounds, s.port.clone()));
    let original = screens.clone();
    for (i, s) in screens.iter_mut().enumerate() {
        let others = original
            .iter()
            .enumerate()
            .filter(|(j, _)| i != *j)
            .map(|(_, d)| d);
        if others.clone().any(|d| d.monitor.key == s.monitor.key) {
            s.monitor.key = s.port.clone();
        }
        s.monitor.mirrored = others.clone().any(|d| d.handle == s.handle);
        if others.clone().any(|d| d.monitor.name == s.monitor.name) {
            s.monitor.name = format!("{} · {}", s.monitor.name, i + 1);
        }
    }
    for (i, s) in screens.iter().enumerate() {
        if screens[..i].iter().any(|d| d.monitor.key == s.monitor.key) {
            return None;
        }
    }
    Some(screens)
}

#[cfg(test)]
pub fn test_desktop() -> Vec<[i32; 4]> {
    let screens = discover().unwrap();
    let bounds = screens.iter().map(|s| s.bounds).collect();
    *SCREENS.write().unwrap() = screens;
    READY.store(REQUEST.load(SeqCst), SeqCst);
    bounds
}

#[cfg(test)]
mod tests {
    use super::*;
    fn screen(handle: usize) -> Screen {
        Screen {
            handle,
            port: format!("port{handle}"),
            bounds: [-100, -100, 0, 0],
            monitor: Monitor {
                name: "Model".into(),
                primary: false,
                mirrored: false,
                key: format!("unit{handle}"),
            },
        }
    }
    #[test]
    fn bounds_mirroring_and_collisions() {
        let a = screen(1);
        assert!(a.contains(POINT { x: -100, y: -1 }));
        assert!(!a.contains(POINT { x: 0, y: -1 }));
        let mut b = screen(2);
        b.monitor.key = a.monitor.key.clone();
        let list = resolve(vec![a.clone(), b.clone()]).unwrap();
        assert_ne!(list[0].monitor.key, list[1].monitor.key);
        assert_ne!(list[0].monitor.name, list[1].monitor.name);
        b.handle = 1;
        assert!(
            resolve(vec![a.clone(), b])
                .unwrap()
                .iter()
                .all(|d| d.monitor.mirrored)
        );
        assert!(resolve(vec![a.clone(), a]).is_none());
    }
    #[test]
    fn identity_ignores_timing_and_desktop_layout() {
        let mut data = [0u8; 128];
        data[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
        let identify = |mut b: [u8; 128]| {
            b[127] = 0u8.wrapping_sub(b[..127].iter().copied().fold(0, u8::wrapping_add));
            serial_key(&b)
        };
        assert_eq!(identify(data), None);
        data[12] = 1;
        let first = identify(data).unwrap();
        data[40] = 42;
        assert_eq!(identify(data).unwrap(), first);
        data[12] = 2;
        assert_ne!(identify(data).unwrap(), first);
        let a = screen(1);
        let mut b = a.clone();
        b.handle = 2;
        b.monitor.primary = true;
        b.bounds = [0, 0, 100, 100];
        assert_eq!(resolve(vec![b]).unwrap()[0].monitor.key, a.monitor.key);
    }
    #[test]
    #[ignore = "Requires a local Windows display"]
    fn attached_displays() {
        let screens = discover().unwrap();
        assert!(!screens.is_empty());
        for s in &screens {
            println!(
                "{} primary={} mirrored={} serial_available={}",
                s.monitor.name,
                s.monitor.primary,
                s.monitor.mirrored,
                s.port != s.monitor.key
            );
            assert!(s.contains(POINT {
                x: s.bounds[0],
                y: s.bounds[1]
            }));
        }
        assert_eq!(screens, discover().unwrap());
        // Query real desktop coordinates without moving the pointer.
        *SCREENS.write().unwrap() = screens.clone();
        READY.store(REQUEST.load(SeqCst), SeqCst);
        let mut cfg = Settings::default();
        for screen in &screens {
            let pt = POINT {
                x: screen.bounds[0],
                y: screen.bounds[1],
            };
            let (alias, mode) = at(pt, &cfg).unwrap();
            assert_eq!(mode, Mode::Always);
            assert!(still_on(pt, alias));
            for mode in [Mode::RestoreOnEntry, Mode::Disabled] {
                cfg.monitors.insert(screen.monitor.key.clone(), mode);
                assert_eq!(at(pt, &cfg), Some((alias, mode)));
            }
            cfg.monitors.clear();
        }
        invalidate();
        assert_eq!(at(POINT::default(), &cfg), None);
    }
}
