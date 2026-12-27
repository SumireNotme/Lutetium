//! Isolated Win32 tests. Never switch desktops, move the cursor, inject
//! input, or issue foreground requests against anything but the test pair.
use super::*;
use std::{ptr::null, sync::mpsc::*, thread, time::Duration};
use windows_sys::Win32::System::StationsAndDesktops::*;

fn desktop_test(body: impl FnOnce(usize) + Send + 'static) {
    const KEY: &str = "LUTETIUM_PRIVATE_TEST_DESKTOP";
    let rights = DESKTOP_CREATEWINDOW | DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS;
    let Ok(tag) = std::env::var(KEY) else {
        // Keep ownership outside the process that creates input queues.
        // Windows sometimes holds a queue reference until process exit.
        let tag = format!("Lutetium-test-{}-{}", std::process::id(), unsafe {
            GetCurrentThreadId()
        });
        let desktop = unsafe {
            CreateDesktopW(
                common::ipc::wide(&tag).as_ptr(),
                null(),
                null(),
                0,
                rights,
                null(),
            )
        };
        assert!(!desktop.is_null(), "CreateDesktopW {}", unsafe {
            GetLastError()
        });
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--nocapture",
                "--exact",
                thread::current().name().unwrap(),
            ])
            .env(KEY, tag)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        println!("{text}");
        assert_ne!(
            unsafe { CloseDesktop(desktop) },
            0,
            "CloseDesktop {}",
            unsafe { GetLastError() }
        );
        assert!(
            output.status.success() && text.contains("1 passed"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    assert!(tag.starts_with("Lutetium-test-"));
    let desktop = unsafe { OpenDesktopW(common::ipc::wide(&tag).as_ptr(), 0, 0, rights) };
    assert!(!desktop.is_null());
    let handle = desktop as usize;
    let result = thread::spawn(move || {
        let previous = unsafe { GetThreadDesktop(GetCurrentThreadId()) };
        assert_ne!(unsafe { SetThreadDesktop(handle as HDESK) }, 0);
        body(handle);
        assert_ne!(unsafe { SetThreadDesktop(previous) }, 0);
    })
    .join();
    if unsafe { CloseDesktop(desktop) } == 0 {
        assert_eq!(unsafe { GetLastError() }, ERROR_BUSY);
        println!("Private desktop held until test child exits");
    }
    result.unwrap();
}

fn window(x: i32, topmost: bool) -> Window {
    unsafe {
        let h = CreateWindowExW(
            if topmost { WS_EX_TOPMOST } else { 0 },
            windows_sys::w!("STATIC"),
            null(),
            WS_POPUP,
            x,
            10,
            160,
            90,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        assert!(!h.is_null());
        ShowWindow(h, SW_SHOWNOACTIVATE);
        let w = Window::from(h);
        assert!(w.pid == GetCurrentProcessId() && IsWindowVisible(h) != 0);
        assert_eq!(
            GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0,
            topmost
        );
        w
    }
}

#[test]
#[ignore = "Private Windows desktop with real style changes"]
fn style_race() {
    desktop_test(|_| unsafe {
        let w = window(20, false);
        let atom = w.class_atom();
        assert!(w.ready_for_request(atom));
        let ex = GetWindowLongW(w.raw(), GWL_EXSTYLE);
        for mask in [WS_EX_NOACTIVATE, WS_EX_TRANSPARENT, WS_EX_TOOLWINDOW] {
            SetWindowLongW(w.raw(), GWL_EXSTYLE, ex | mask as i32);
            assert_ne!(GetWindowLongW(w.raw(), GWL_EXSTYLE) as u32 & mask, 0);
            assert_eq!(Window::from(w.raw()), w);
            assert!(
                !w.ready_for_request(atom),
                "style changed but activation was still allowed"
            );
            SetWindowLongW(w.raw(), GWL_EXSTYLE, ex);
            assert!(w.ready_for_request(atom));
        }
        EnableWindow(w.raw(), 0);
        assert!(!w.ready_for_request(atom));
        EnableWindow(w.raw(), 1);
        ShowWindow(w.raw(), SW_HIDE);
        assert!(!w.ready_for_request(atom));
        DestroyWindow(w.raw());
        assert!(w.style().is_none());
    });
}

fn owner(desktop: usize, x: i32, top: bool) -> (Window, Sender<()>, thread::JoinHandle<()>) {
    let (tx, rx) = channel();
    let (end, stop) = channel();
    let thread = thread::spawn(move || unsafe {
        let previous = GetThreadDesktop(GetCurrentThreadId());
        assert_ne!(SetThreadDesktop(desktop as HDESK), 0);
        let w = window(x, top);
        tx.send(w).unwrap();
        let mut m = MSG::default();
        while matches!(stop.try_recv(), Err(TryRecvError::Empty)) {
            while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&m);
            }
            MsgWaitForMultipleObjectsEx(0, null(), 2, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
        DestroyWindow(w.raw());
        assert_ne!(SetThreadDesktop(previous), 0);
    });
    (
        rx.recv_timeout(Duration::from_secs(3)).unwrap(),
        end,
        thread,
    )
}

#[test]
#[ignore = "Controlled queues on an inactive private desktop only"]
fn private_topmost_matrix() {
    desktop_test(move |desktop| unsafe {
        let mut order = [(false, false), (true, false), (false, true), (true, true)];
        if std::env::var_os("LUTETIUM_REVERSE_MATRIX").is_some() {
            order.reverse();
        }
        for (top_a, top_b) in order {
            let (a, end_a, ta) = owner(desktop, 10, top_a);
            let (b, end_b, tb) = owner(desktop, 220, top_b);
            PeekMessageW(&mut MSG::default(), null_mut(), 0, 0, PM_NOREMOVE);
            let mut observed = 0;
            let mut positive = 0;
            let mut peak = 0;
            let mut phase_max = [0u128; 3];
            for i in 0..40 {
                let (source, target) = if i % 2 == 0 { (a, b) } else { (b, a) };
                responsive(source).unwrap();
                responsive(target).unwrap();
                let atom = target.class_atom();
                let start = Instant::now();
                let mut first = Link::make(source.thread).expect("source");
                let mut second = Link::make(target.thread).expect("target");
                let allowed = target.ready_for_request(atom);
                let before = Instant::now();
                let ret = allowed && SetForegroundWindow(target.raw()) != 0;
                let after = Instant::now();
                let released = second.release();
                assert!(first.release() && released && allowed);
                peak = peak.max(start.elapsed().as_micros());
                for (high, elapsed) in
                    phase_max
                        .iter_mut()
                        .zip([before - start, after - before, after.elapsed()])
                {
                    *high = (*high).max(elapsed.as_micros());
                }
                positive += usize::from(ret);
                observed += usize::from(foreground() == target);
            }
            println!(
                "topmost=({top_a},{top_b}) paired_links=40 api_positive={positive} immediate_foreground={observed} max_link_us={peak} max_phases_us={phase_max:?}"
            );
            end_a.send(()).unwrap();
            end_b.send(()).unwrap();
            ta.join().unwrap();
            tb.join().unwrap();
        }
    });
}
