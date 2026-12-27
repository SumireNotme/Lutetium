//! Manual 45-second test. The reader only permits the two child processes.
use super::*;
use std::process::Command as Process;
pub static PAIR: std::sync::OnceLock<[u32; 2]> = std::sync::OnceLock::new();
#[test]
#[ignore = "Physical mouse and keyboard required"]
fn paired_windows() {
    let exe = std::env::current_dir()
        .unwrap()
        .join("../../target/release/examples/probe.exe");
    let mut left = Process::new(&exe).arg("0").spawn().unwrap();
    let mut right = Process::new(exe).arg("1").spawn().unwrap();
    PAIR.set([left.id(), right.id()]).unwrap();
    let c = Settings {
        enabled: true,
        ..Default::default()
    };
    let (tr, writer, observer) = trace::start(&c);
    let view = Arc::new(Mutex::new(View {
        version: VERSION,
        settings: c,
        revision: 1,
        monitors: Vec::new(),
        status: String::new(),
        error: String::new(),
        marker: false,
        diagnostics: tr.health(),
        stopping: false,
        locked: false,
        available: [false; 2],
    }));
    let t = tr.clone();
    let displays = displays::start(tr.clone(), view.clone());
    let focus = std::thread::spawn(move || runtime::run(t, view));
    left.wait().unwrap();
    right.wait().unwrap();
    platform::gate(focus::OFF, true);
    tr.quit.store(true, SeqCst);
    runtime::shutdown(&tr, [focus, observer, displays]);
    writer.join().unwrap();
    let file = common::data().join("logs/field-020/summary.json");
    println!("{}", std::fs::read_to_string(file).unwrap());
}

// Run alone. With PAIR unset the test build rejects every target, even on a
// real desktop. Exercise registration, readers, logger and policy without focus.
#[test]
#[ignore = "Local desktop measurement, run alone with --nocapture"]
fn diagnostic_load() {
    measure(false);
}

#[test]
#[ignore = "Hold the settings lock in a separate test process. No real targets"]
fn shared_sampling_gap() {
    measure(true);
}

fn measure(pause: bool) {
    use std::{thread, time::Instant};
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::*};
    fn cpu_us() -> u64 {
        let mut k = FILETIME::default();
        let mut u = FILETIME::default();
        unsafe {
            assert_ne!(
                GetProcessTimes(
                    GetCurrentProcess(),
                    &mut FILETIME::default(),
                    &mut FILETIME::default(),
                    &mut k,
                    &mut u
                ),
                0
            );
        }
        let ticks = |a: FILETIME| ((a.dwHighDateTime as u64) << 32) + a.dwLowDateTime as u64;
        (ticks(k) + ticks(u)) / 10
    }
    assert!(PAIR.get().is_none());
    for (full_trace, load) in [(false, false), (true, false), (true, true)] {
        if pause && (!full_trace || load) {
            continue;
        }
        let c = Settings {
            enabled: true,
            full_trace,
            ..Default::default()
        };
        let (tr, writer, observer) = trace::start(&c);
        let view = Arc::new(Mutex::new(View {
            version: VERSION,
            settings: c,
            revision: 1,
            monitors: vec![],
            status: String::new(),
            error: String::new(),
            marker: false,
            diagnostics: tr.health(),
            stopping: false,
            locked: false,
            available: [false; 2],
        }));
        tr.simple("start");
        let displays = displays::start(tr.clone(), view.clone());
        let t = tr.clone();
        let focus = thread::spawn(move || runtime::run(t, view));
        thread::sleep(Duration::from_millis(500));
        let base = cpu_us();
        let start = Instant::now();
        if pause {
            // Same lock is acquired by the core and tried by the observer.
            // The test forces this particular cause, not a diagnosis of field gaps.
            let guard = tr.cfg.lock().unwrap();
            thread::sleep(Duration::from_millis(320));
            drop(guard);
            thread::sleep(Duration::from_millis(650));
        } else if load {
            thread::scope(|scope| {
                for _ in 0..4 {
                    scope.spawn(|| {
                        while start.elapsed() < Duration::from_secs(5) {
                            std::hint::spin_loop();
                        }
                    });
                }
                for _ in 0..500 {
                    for _ in 0..100 {
                        tr.simple("test_load");
                    }
                    thread::sleep(Duration::from_millis(8));
                }
            });
        } else {
            thread::sleep(Duration::from_secs(5));
        }
        println!(
            "full={full_trace} load={load} wall={:?} cpu_us={}",
            start.elapsed(),
            cpu_us() - base
        );
        tr.quit.store(true, SeqCst);
        runtime::shutdown(&tr, [focus, observer, displays]);
        writer.join().unwrap();
        let r: serde_json::Value = serde_json::from_slice(
            &std::fs::read(common::data().join("logs/field-020/summary.json")).unwrap(),
        )
        .unwrap();
        let a = &r["analysis"];
        println!(
            "{} gaps={} max_interval={} max_us={} writer_ms={} lost={}",
            a["counts"],
            a["groups"],
            a["max_observe_ms"],
            a["max_us"],
            r["max_writer_lag_ms"],
            a["lost"]
        );
        println!("max engine interval {} ms", a["max_engine_ms"]);
        assert!(a["counts"]["attempt"].is_null());
        assert_eq!(a["lost"], 0);
        assert_eq!(a["counts"]["observe"].is_number(), full_trace);
        if pause {
            for kind in ["sample_gap", "obs_config_busy"] {
                assert!(a["counts"][kind].as_u64().unwrap() >= 1);
            }
            for kind in ["uncertain.engine_gap", "uncertain.observer_gap"] {
                assert!(a["groups"][kind].as_u64().unwrap() >= 1);
            }
        }
        assert!(!tr.failed.load(SeqCst));
    }
}

#[test]
#[ignore = "Passive physical gesture probe, run alone. Test Reader forbids all targets."]
fn physical_switches() {
    assert!(PAIR.get().is_none());
    let c = Settings {
        enabled: true,
        ..Default::default()
    };
    let (tr, writer, observer) = trace::start(&c);
    let view = Arc::new(Mutex::new(View {
        version: VERSION,
        settings: c,
        revision: 1,
        monitors: Vec::new(),
        status: String::new(),
        error: String::new(),
        marker: false,
        diagnostics: tr.health(),
        stopping: false,
        locked: false,
        available: [false; 2],
    }));
    let t = tr.clone();
    let displays = displays::start(tr.clone(), view.clone());
    let focus = std::thread::spawn(move || runtime::run(t, view));

    for _ in 0..1200 {
        if common::home().join("finish").exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    tr.quit.store(true, SeqCst);
    runtime::shutdown(&tr, [focus, observer, displays]);
    writer.join().unwrap();
}
