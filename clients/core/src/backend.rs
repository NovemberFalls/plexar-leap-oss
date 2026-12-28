//! The OS seams. Each client implements these for its platform; `fakes`
//! implements them for tests on any OS.

use crate::plan::PlannedEvent;
use crate::privacy::{AxNode, CapturePlan, ProcessProbe, TargetBinding, WindowInfo};
use crate::protocol::{AxElement, DisplayInfo, Mode};

/// One encoded frame.
#[derive(Debug, Clone)]
pub struct Frame {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// The process the pixels came from: Some(binding) for a Private-mode
    /// frame built only from that process's windows, None for full screen.
    pub owner: Option<TargetBinding>,
}

/// Pixels as captured: packed rows, `depth` bytes each. The order of the colors is the backend's.
#[derive(Debug, Clone)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub depth: usize,
    pub data: Vec<u8>,
}

/// `Accessibility::act` with `Insert`: the field refuses text set from outside,
/// as web pages do on Linux. In drive mode it is focused and typed into instead.
pub const NOT_TAKEN: &str = "bad_command: the field did not take the text";

/// A text read in a picture, with its `[x, y, w, h]`.
pub type Word = (String, [f64; 4]);

pub trait Capture {
    /// Re-read the display layout before bounds are used for a frame
    /// (#748). Default: no-op for backends that already read live
    /// coordinates (X11) or cannot change (portal snapshots). The session
    /// calls this at the top of every capture cycle.
    fn refresh(&mut self) {}
    fn displays(&self) -> Vec<DisplayInfo>;
    /// `[x, y, w, h]` of a display in global points.
    fn display_bounds(&self, display: u32) -> Option<[f64; 4]>;
    /// Top-level windows with their owning process (for Private mode).
    fn windows(&self) -> Vec<WindowInfo>;
    /// On-screen windows of password managers (`privacy::is_password_manager`),
    /// `[x, y, w, h]` in global points: `grab` blacks them out when the plan
    /// lists them. Default: none, for a backend that cannot list windows
    /// (the Wayland portal hands over finished frames).
    fn password_manager_windows(&self) -> Vec<[f64; 4]> {
        Vec::new()
    }
    /// Private mode: password manager windows when only `target_pid`'s own
    /// windows can cover its vaults. Default: same as `password_manager_windows`.
    fn password_manager_windows_for(&self, _target_pid: Option<u32>) -> Vec<[f64; 4]> {
        self.password_manager_windows()
    }
    /// Capture what `plan` allows: its region, masked to `plan.keep` when set,
    /// with `plan.hide` blacked out (`privacy::black_out`) before encoding.
    /// Windows: Windows.Graphics.Capture (per window in Private mode).
    /// Linux: X11 per-window capture, or the ScreenCast portal on Wayland.
    fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String>;
    /// The same as a full screen `grab`, not scaled and not encoded: for looking many times a second.
    fn pixels(&mut self, _display: u32, _plan: &CapturePlan) -> Result<Pixels, String> {
        Err("this system cannot look fast enough".into())
    }
    /// The words in what a full screen `grab` of `plan` shows, read on this computer: each piece of a line with its
    /// `[x, y, w, h]` in global points. Default: none, for a system without a reader.
    fn words(&mut self, _display: u32, _plan: &CapturePlan) -> Vec<Word> {
        Vec::new()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AxAction {
    Press,
    Focus,
    Insert(String),
}

/// Whether `e` still represents the same element `el` from an earlier table.
pub fn same_element(e: &AxElement, el: &AxElement) -> bool {
    e.role == el.role
        && (
            e.title.as_ref(),
            e.label.as_ref(),
            e.placeholder.as_ref(),
            e.id.as_ref(),
        ) == (
            el.title.as_ref(),
            el.label.as_ref(),
            el.placeholder.as_ref(),
            el.id.as_ref(),
        )
        && (e.x - el.x).abs() <= 1
        && (e.y - el.y).abs() <= 1
        && (e.w - el.w).abs() <= 1
        && (e.h - el.h).abs() <= 1
}

pub trait Accessibility {
    /// The bound target's accessibility tree, rects in pixels of the frame
    /// that shows `region` at `frame` size. Reads only that process.
    /// Windows: UI Automation. Linux: AT-SPI.
    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String>;
    /// Re-check one element from the last `tree` read before acting on it.
    /// Default: re-reads the tree and matches with [`same_element`].
    fn verify(
        &mut self,
        target: TargetBinding,
        region: [f64; 4],
        frame: [u32; 2],
        el: &AxElement,
    ) -> Result<AxElement, String> {
        let tree = self.tree(target, region, frame)?;
        let (now, _) = crate::privacy::element_table(&tree, target, frame);
        now.into_iter()
            .find(|e| same_element(e, el))
            .ok_or_else(|| "stale_target".into())
    }
    /// Act on an element without the pointer (invoke, focus, set value).
    /// Returns the `observed.via` value: ax-press, ax-focus, ax-insert, ax-value.
    fn act(&mut self, target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String>;
}

pub trait Input {
    /// `input_backend` in session.create.
    fn name(&self) -> &'static str;
    /// Post events. Background mode delivers to `target` only (no pointer
    /// takeover); drive mode posts system input. Returns `observed.via`.
    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String>;
    /// Keys and buttons the agent holds down now (`plan::Held::names`). A
    /// backend that posts system input tracks them, leaves them out of its
    /// "user holds a modifier" check, and lets go of them in `release_all`.
    fn held(&self) -> Vec<String> {
        Vec::new()
    }
    /// Let go of everything the agent holds; returns what was released. The
    /// session calls it on Esc twice, user takeover, a failed post, `release
    /// all` and exit. A backend whose post fails part way through also
    /// releases before returning the error.
    fn release_all(&mut self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    /// Let go as a stop does (Esc twice, takeover, a failed post, exit): a
    /// held mouse button first goes back to where it went down
    /// (`Held::let_go_events`), so the control it was dragged onto does not
    /// fire. Backends that hold a button override it.
    fn let_go(&mut self) -> Result<Vec<String>, String> {
        self.release_all()
    }
}

/// Every OS seam a client needs, boxed so the session is OS-neutral.
pub struct Backends {
    pub capture: Box<dyn Capture>,
    pub ax: Box<dyn Accessibility>,
    pub input: Box<dyn Input>,
    pub probe: Box<dyn ProcessProbe>,
}
