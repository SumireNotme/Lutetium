use common::{Settings, ipc::wide};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{Foundation::*, Storage::FileSystem::*, System::Registry::*},
    w,
};
pub fn load(dir: &Path) -> (Settings, String) {
    let file = dir.join("settings.toml");
    if !file.exists() {
        return (Settings::default(), String::new());
    }
    if let Ok(txt) = fs::read_to_string(&file)
        && let Ok(cfg) = toml::from_str::<Settings>(&txt)
        && cfg.valid()
    {
        return (cfg, String::new());
    }
    if fs::copy(&file, dir.join("settings.invalid.bak")).is_err() {
        return (
            Settings::default(),
            "Cannot back up invalid settings".into(),
        );
    }
    (
        Settings::default(),
        "Invalid settings backed up. Focus is off.".into(),
    )
}
// Limit writes to our own command shape. Keep the old value for rollback:
// the configured checkbox can disagree with an entry from an older folder.
#[cfg(not(test))]
fn run_key() -> Vec<u16> {
    wide(r"Software\Microsoft\Windows\CurrentVersion\Run")
}
#[cfg(test)]
fn run_key() -> Vec<u16> {
    wide(&format!(
        r"Software\Lutetium-Registry-Test-{}",
        std::process::id()
    ))
}
fn owned(command: &[u16]) -> bool {
    let Some(command) = command.strip_suffix(&[0]) else {
        return false;
    };
    let Ok(cmd) = String::from_utf16(command) else {
        return false;
    };
    let Some(path) = cmd
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix("\" --startup"))
    else {
        return false;
    };
    !path.contains(['\0', '"'])
        && Path::new(path).is_absolute()
        && Path::new(path).file_name().is_some_and(|name| {
            name.eq_ignore_ascii_case("Lutetium.exe")
                || name.eq_ignore_ascii_case("lutetium-engine.exe") // through 0.1.5
        })
}
pub fn registration() -> io::Result<Option<Vec<u16>>> {
    unsafe {
        let mut h = null_mut();
        let err = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            run_key().as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut h,
        );
        if err == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if err != 0 {
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        let mut kind = 0;
        let mut data = vec![0u16; 32768];
        let mut size = (data.len() * 2) as u32;
        let result = RegQueryValueExW(
            h,
            w!("Lutetium"),
            null(),
            &mut kind,
            data.as_mut_ptr().cast(),
            &mut size,
        );
        RegCloseKey(h);
        if result == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if result != 0 {
            return Err(io::Error::from_raw_os_error(result as i32));
        }
        data.truncate(size as usize / 2);
        if kind != REG_SZ || !size.is_multiple_of(2) || !owned(&data) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Conflicting startup value",
            ));
        }
        Ok(Some(data))
    }
}
pub fn startup(enable: bool) -> io::Result<Option<Vec<u16>>> {
    let old = registration()?;
    let exe = common::home().join("Lutetium.exe");
    let cmd = wide(&format!("\"{}\" --startup", exe.display()));
    if enable && cmd.len() > 260 {
        return Err(io::Error::other("Startup path too long"));
    }
    let desired = enable.then_some(cmd.as_slice());
    if old.as_deref() != desired {
        set_registration(desired)?;
    }
    Ok(old)
}
pub fn rollback_startup(old: Option<&[u16]>) -> io::Result<()> {
    registration()?;
    set_registration(old)
}
fn set_registration(command: Option<&[u16]>) -> io::Result<()> {
    unsafe {
        let mut h = null_mut();
        let options = if cfg!(test) {
            REG_OPTION_VOLATILE
        } else {
            REG_OPTION_NON_VOLATILE
        };
        let err = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            run_key().as_ptr(),
            0,
            null(),
            options,
            KEY_SET_VALUE,
            null(),
            &mut h,
            null_mut(),
        );
        if err != 0 {
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        let status = if let Some(cmd) = command {
            RegSetValueExW(
                h,
                w!("Lutetium"),
                0,
                REG_SZ,
                cmd.as_ptr().cast(),
                size_of_val(cmd) as u32,
            )
        } else {
            RegDeleteValueW(h, w!("Lutetium"))
        };
        RegCloseKey(h);
        if status == ERROR_SUCCESS || (command.is_none() && status == ERROR_FILE_NOT_FOUND) {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(status as i32))
        }
    }
}

#[test]
#[ignore = "Volatile private registry key only. Never uses the Run key"]
fn isolated_registration() {
    struct Cleanup;
    impl Drop for Cleanup {
        fn drop(&mut self) {
            unsafe {
                RegDeleteKeyW(HKEY_CURRENT_USER, run_key().as_ptr());
            }
        }
    }
    assert!(registration().unwrap().is_none());
    let _cleanup = Cleanup;
    let previous = wide(r#""C:\Old folder\Lutetium.exe" --startup"#);
    set_registration(Some(&previous)).unwrap();
    let old = startup(true).unwrap();
    assert_eq!(old.as_ref(), Some(&previous));
    let live = registration().unwrap().unwrap();
    assert!(owned(&live));
    assert_ne!(live, previous);
    rollback_startup(old.as_deref()).unwrap();
    assert_eq!(registration().unwrap(), Some(previous));
    startup(false).unwrap();
    assert!(registration().unwrap().is_none());
    let legacy = wide(r#""C:\Old folder\lutetium-engine.exe" --startup"#);
    set_registration(Some(&legacy)).unwrap();
    assert_eq!(startup(true).unwrap(), Some(legacy));
    assert_eq!(registration().unwrap(), Some(live));
    assert!(!owned(&wide(
        r#""C:\Old folder\lutetium-engine.exe" --startup extra"#
    )));
    set_registration(Some(&wide(r#""C:\other.exe" --startup"#))).unwrap();
    assert!(startup(false).is_err());
    assert!(startup(true).is_err());
    assert_eq!(
        registration().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}
pub fn save(dir: &Path, c: &Settings) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    if !c.valid() {
        return Err(io::Error::other("Invalid settings"));
    }
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("settings.{}.tmp", std::process::id()));
    let file = dir.join("settings.toml");
    let mut f = File::create(&tmp)?;
    f.write_all(
        toml::to_string_pretty(c)
            .map_err(io::Error::other)?
            .as_bytes(),
    )?;
    f.sync_all()?;
    drop(f);
    let path = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    if unsafe {
        MoveFileExW(
            path(&tmp).as_ptr(),
            path(&file).as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn save_rejects_non_directory_without_overwriting() {
        let exe = std::env::current_exe().unwrap();
        assert!(save(&exe, &Settings::default()).is_err());
    }
    #[test]
    fn persistence() {
        let dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join("test-config");
        let mut s = Settings::default();
        save(&dir, &s).unwrap();
        assert!(load(&dir).0.monitors.is_empty());
        s.monitors
            .insert("0011223344556677".into(), common::Mode::RestoreOnEntry);
        s.monitors
            .insert("aabbccddeeff1234".into(), common::Mode::Disabled);
        s.delay_ms = 0;
        s.manual = false;
        s.resume_ms = 500;
        s.shortcuts.swap(0, 1);
        s.excluded.push(common::apps::Application {
            path: r"C:\Test\app.exe".into(),
            app_id: "Family!App".into(),
        });
        save(&dir, &s).unwrap();
        assert_eq!(load(&dir).0, s);
        let file = dir.join("settings.toml");
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("restore_on_entry"));
        let legacy = text.replace("restore_on_entry", "on_monitor_entry");
        fs::write(&file, &legacy).unwrap();
        assert_eq!(load(&dir).0, s);
        assert_eq!(fs::read_to_string(&file).unwrap(), legacy);
        fs::write(dir.join("settings.toml"), "bad").unwrap();
        assert!(!load(&dir).0.enabled);
        assert!(dir.join("settings.invalid.bak").exists());
    }
}
