//! Where the time of a look goes on this computer. Prints times only.
#![cfg(windows)]

use std::time::Instant;

use leap_core::privacy::CapturePlan;
use leap_windows::win;

/// `cargo test --release -p leap-windows --test speed -- --ignored --nocapture`
#[test]
#[ignore = "reads the real screen"]
fn a_look() {
    win::init().unwrap();
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
    for round in 0..3 {
        let t = Instant::now();
        let mut b = win::backends(None, false).unwrap();
        let made = ms(t);
        let t = Instant::now();
        let monitor = win::monitor::Monitor::start().unwrap();
        println!("round {round}: backends {made:.0}, hooks {:.0}", ms(t));
        for look in 0..3 {
            let bounds = b.capture.display_bounds(1).unwrap();
            let t = Instant::now();
            let windows = b.capture.windows();
            let listed = ms(t);
            let plan = CapturePlan {
                region: bounds,
                hide_password_managers: true,
                keep: None,
                windows: None,
                hide: Vec::new(),
                target_pid: None,
            };
            let t = Instant::now();
            let frame = b.capture.grab(1, &plan).unwrap();
            let grabbed = ms(t);
            let t = Instant::now();
            let front = windows.iter().find(|w| w.on_screen).unwrap().owner;
            let tree = b.ax.tree(front, bounds, [frame.width, frame.height]).map(|t| t.len());
            println!(
                "  look {look}: windows {listed:.0}, picture {grabbed:.0}, controls {:.0} {tree:?}",
                ms(t)
            );
        }
        let plan = CapturePlan {
            region: b.capture.display_bounds(1).unwrap(),
            keep: None,
            windows: None,
            hide: Vec::new(),
            target_pid: None,
            hide_password_managers: true,
        };
        let t = Instant::now();
        let words = b.capture.words(1, &plan).len();
        println!("  words {:.0} ({words})", ms(t));
        let t = Instant::now();
        drop((b, monitor));
        println!("  end {:.0}", ms(t));
    }
}
