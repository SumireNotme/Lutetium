use super::*;
use std::{fs, path::Path};

#[test]
#[ignore = "Run only from a separately copied test executable in a marked settings-run directory"]
fn isolated_failed_off() {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().canonicalize().unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("work/accept021")
        .canonicalize()
        .unwrap();
    assert_eq!(
        dir.parent(),
        Some(root.as_path()),
        "Unexpected test location"
    );
    assert!(
        dir.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("settings-run-")
    );
    assert_eq!(
        fs::read_to_string(dir.join(".lutetium-settings-lab"))
            .unwrap()
            .trim(),
        "Lutetium isolated settings lab v1"
    );
    let data = common::data();
    assert_eq!(data.parent().unwrap().canonicalize().unwrap(), dir);
    assert_eq!(data.file_name().unwrap(), "data");
    assert!(!data.exists(), "Refusing to use existing data");
    fs::create_dir(&data).unwrap();

    let settings = Settings {
        enabled: true,
        shortcuts: [
            common::Shortcut {
                modifiers: 15,
                key: 120,
            },
            common::Shortcut {
                modifiers: 15,
                key: 122,
            },
        ],
        ..Default::default()
    };
    assert!(settings.valid());
    config::save(&data, &settings).unwrap();
    let mut keys = hotkeys::Registry::start(null_mut(), settings.shortcuts);
    assert_eq!(keys.available(), [true, true], "Test shortcuts unavailable");
    let (tr, _events) = trace::channel(&settings, 256);
    let view = Arc::new(Mutex::new(View {
        version: VERSION,
        revision: 1,
        settings: settings.clone(),
        monitors: Vec::new(),
        status: "Test".into(),
        error: String::new(),
        marker: false,
        diagnostics: String::new(),
        stopping: false,
        locked: false,
        available: keys.available(),
    }));
    let temp = data.join(format!("settings.{}.tmp", std::process::id()));
    fs::create_dir(&temp).unwrap();
    let mut off = settings.clone();
    off.enabled = false;
    update(&mut keys, &view, &tr, 1, off.clone());
    {
        let v = view.lock().unwrap();
        assert!(!v.settings.enabled);
        assert_eq!(v.error, OFF_WARNING);
        assert_eq!(v.revision, 2);
    }
    assert!(
        config::load(&data).0.enabled,
        "Failed write must retain prior disk state"
    );
    assert_ne!(platform::GATE.load(SeqCst) & focus::OFF, 0);

    // Stale On must not change the in-memory state or the warning.
    update(&mut keys, &view, &tr, 1, settings);
    {
        let v = view.lock().unwrap();
        assert!(!v.settings.enabled);
        assert_eq!(v.error, OFF_WARNING);
        assert_eq!(v.revision, 2);
    }
    fs::remove_dir(&temp).unwrap();
    update(&mut keys, &view, &tr, 2, off);
    let v = view.lock().unwrap();
    assert!(!v.settings.enabled && v.error.is_empty());
    assert_eq!(v.revision, 3);
    assert!(!config::load(&data).0.enabled);
    assert_eq!(platform::GATE.load(SeqCst) & focus::OFF, 0);
}
