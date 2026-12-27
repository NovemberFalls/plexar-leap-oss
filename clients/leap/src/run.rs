//! One task from start to end: the client (screen, controls, input) on this
//! thread, the engine and the planner on another.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{TryRecvError, channel};
use std::time::Duration;

use leap_core::backend::Backends;
use leap_core::privacy::{CaptureScope, TargetBinding};
use leap_core::protocol::Mode;
use leap_core::runner::{FAKE_TARGET, log_lines};
use leap_core::session::UserMonitor;
use leap_core::transport::mem_pair;
use leap_core::{Client, ClientConfig, fakes};

use crate::desktop::Desktop;
use crate::engine::{Engine, Shared, Ui};
use crate::planner::Planner;
use crate::play::{self, Order, Reply};

pub struct Job {
    pub mode: Mode,
    /// Work in this app only. None: the whole desktop.
    pub app: Option<String>,
    /// A simulated desktop: nothing captured or touched.
    pub fake: bool,
}

struct Parts {
    target: Option<TargetBinding>,
    backends: Backends,
    monitor: UserMonitor,
    desktop: Option<Box<dyn Desktop>>,
}

#[cfg(windows)]
fn parts(job: &Job) -> Result<Parts, String> {
    use leap_windows::win;
    let target = job.app.as_deref().map(win::find_target).transpose()?;
    let monitor = win::monitor::Monitor::start()?;
    let mut desktop = crate::desktop::WinDesktop::default();
    desktop.only = target;
    Ok(Parts {
        target,
        backends: win::backends(target, job.mode == Mode::Background)?,
        monitor: Box::new(move || monitor.drain()),
        // Moving windows brings them forward; background work must not.
        desktop: (job.mode != Mode::Background).then(|| Box::new(desktop) as Box<dyn Desktop>),
    })
}

#[cfg(target_os = "linux")]
fn parts(job: &Job) -> Result<Parts, String> {
    use leap_linux::display::{DisplayServer, detect};
    if detect(&|k| std::env::var(k).ok()) == DisplayServer::Wayland {
        return Err(
            "Leap cannot work on a Wayland desktop yet: choose an \"Xorg\" or \"X11\" session when you log in".into(),
        );
    }
    let real = leap_linux::real_backends(job.mode, job.app.as_deref(), true)?;
    let mut monitor = leap_linux::user_monitor(leap_linux::require_monitor(job.mode, real.monitor)?);
    let desktop = crate::linux::LinuxDesktop::new(real.target)?;
    Ok(Parts {
        target: real.target,
        backends: real.backends,
        monitor: Box::new(move || monitor()),
        // Moving windows brings them forward; background work must not.
        desktop: (job.mode != Mode::Background).then(|| Box::new(desktop) as Box<dyn Desktop>),
    })
}

#[cfg(not(any(windows, target_os = "linux")))]
fn parts(_: &Job) -> Result<Parts, String> {
    Err("Leap runs on Windows and Linux only; --fake works anywhere".into())
}

/// The display that shows the largest part of the app's topmost window.
fn display_of(b: &Backends, target: TargetBinding) -> Result<u32, String> {
    let win = (b.capture.windows().into_iter())
        .find(|w| w.owner == target && w.on_screen)
        .ok_or("the app has no visible window")?;
    let overlap = |d: u32| {
        let Some([x, y, w, h]) = b.capture.display_bounds(d) else {
            return 0.0;
        };
        let [wx, wy, ww, wh] = win.rect;
        ((x + w).min(wx + ww) - x.max(wx)).max(0.0) * ((y + h).min(wy + wh) - y.max(wy)).max(0.0)
    };
    (b.capture.displays().iter().map(|d| d.id))
        .max_by(|p, q| overlap(*p).total_cmp(&overlap(*q)))
        .ok_or_else(|| "no display".into())
}

/// Make what the first request needs now. On the thread that calls `run`.
pub fn warm() {
    #[cfg(windows)]
    let _ = leap_windows::win::backends(None, false);
}

/// No request waits: stop capturing. On the thread that calls `run`.
pub fn rest() {
    #[cfg(windows)]
    leap_windows::win::rest();
}

/// On Windows, `win::init` must have run on this thread. Ok and Err are both
/// for the user to read. `note` gets the client's own remarks.
pub fn run(
    job: &Job,
    planner: &mut dyn Planner,
    ui: impl Ui,
    task: &str,
    stop: &Arc<AtomicBool>,
    note: &mut dyn FnMut(String),
) -> Result<String, String> {
    let Parts {
        target,
        backends,
        monitor,
        desktop,
    } = if job.fake {
        let target = job.app.as_ref().map(|_| FAKE_TARGET);
        Parts {
            target,
            backends: fakes::backends(target).0,
            monitor: Box::new(Vec::new),
            desktop: None,
        }
    } else {
        parts(job)?
    };
    let mut cfg = ClientConfig::new("plexar-leap");
    cfg.platform = Some(if cfg!(target_os = "linux") { "linux" } else { "windows" }.into());
    cfg.mode = job.mode;
    cfg.drive_consent = job.mode == Mode::Drive;
    if let (Some(name), Some(binding)) = (&job.app, target) {
        cfg.scope = CaptureScope::Private {
            display: if job.fake { 1 } else { display_of(&backends, binding)? },
            binding,
            name: name.clone(),
        };
    }
    let follow = target.is_none() && !job.fake;
    let shared = Shared {
        stop: stop.clone(),
        ..Default::default()
    };
    let (client_end, engine_end) = mem_pair();
    let mut client = Client::new(cfg, client_end, backends);
    client.set_user_monitor(monitor);
    let (out_tx, out) = channel();
    let engine_shared = shared.clone();
    let mode = job.mode;
    std::thread::scope(|s| {
        s.spawn(move || {
            let bound = target.is_some() || follow;
            let mut e = Engine::new(engine_end, ui, engine_shared, mode, bound, desktop);
            let done = e
                .accept()
                .and_then(|()| planner.warm())
                .and_then(|()| e.run(planner, task));
            let _ = out_tx.send(done);
        });
        let started = client.start(Duration::from_secs(5));
        let mut step = || -> Result<Option<Result<String, String>>, String> {
            if follow && let Some(app) = front_app() {
                client.cfg.focus = Some(app); // lines act on what is in front now
            }
            client.poll_user()?;
            client.pump(Duration::from_millis(4))?;
            if client.stopped() {
                shared.stop.store(true, Ordering::Relaxed);
            }
            let order = shared.play.lock().unwrap().take();
            if let Some(order) = order {
                let app = front_app();
                let out = match &order {
                    Order::Find(job, frame) => play::find(&mut client, job, *frame).map(Reply::Area),
                    Order::Play(job, area) => {
                        play::run(&mut client, job, *area, || front_app() == app).map(Reply::Over)
                    }
                };
                *shared.played.lock().unwrap() = Some(out);
            }
            if shared.want_frame.swap(false, Ordering::Relaxed) && !client.stopped() {
                // The app being worked in may be on another display now.
                if mode == Mode::Drive
                    && !job.fake
                    && let Some(d) = front_display()
                {
                    match &mut client.cfg.scope {
                        CaptureScope::Private { display, .. } | CaptureScope::FullScreen { display } => *display = d,
                    }
                }
                // One failed capture is not the end: the engine asks again
                // or says there is no picture.
                if let Err(e) = client.capture(shared.controls.load(Ordering::Relaxed)) {
                    note(format!("capture: {e}"));
                }
                shared.sent.store(true, Ordering::Release);
            }
            for l in log_lines("note", client.log.drain(..)) {
                note(l);
            }
            match out.try_recv() {
                Ok(done) => Ok(Some(done)),
                Err(TryRecvError::Empty) => Ok(None),
                Err(TryRecvError::Disconnected) => Err("the planner stopped".into()),
            }
        };
        let result = loop {
            if let Err(e) = &started {
                break Err(e.clone());
            }
            match step() {
                Ok(None) => {}
                Ok(Some(done)) => break done,
                // The engine ended: say why, not only that it did.
                Err(e) => break out.try_recv().unwrap_or(Err(e)),
            }
        };
        shared.stop.store(true, Ordering::Relaxed);
        client.release_input();
        drop(client); // the engine's thread sees the end and stops
        result
    })
}

#[cfg(windows)]
use crate::desktop::{front_app, front_display};

#[cfg(target_os = "linux")]
use crate::linux::{front_app, front_display};

#[cfg(not(any(windows, target_os = "linux")))]
fn front_app() -> Option<TargetBinding> {
    None
}

#[cfg(not(any(windows, target_os = "linux")))]
fn front_display() -> Option<u32> {
    None
}
