//! UI Automation on the bound target only: ElementFromHandleBuildCache on each
//! of the target's top-level windows with one cache request (control view,
//! subtree), then `uia::to_ax`. Field values are read afterwards for plain
//! text fields only; a password field, and anything under one, is never read.
//!
//! A Store app is read from its CoreWindow (winlist::owner), never from the
//! frame host that draws every Store app.
//!
//! Acting never touches the pointer: InvokePattern, TogglePattern,
//! SelectionItemPattern, ExpandCollapsePattern, ValuePattern.SetValue and
//! SetFocus on the element the session picked from the table, and as the last
//! press choice LegacyIAccessible DoDefaultAction (classic Win32 controls with
//! none of those patterns). One action is chosen in `uia::plan_act`; never a
//! password field.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use leap_core::backend::{Accessibility, AxAction};
use leap_core::privacy::{AxNode, TargetBinding, is_password_manager};
use leap_core::protocol::AxElement;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationCacheRequest, IUIAutomationElement, IUIAutomationExpandCollapsePattern,
    IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern, IUIAutomationSelectionItemPattern,
    IUIAutomationTextPattern, IUIAutomationTogglePattern, IUIAutomationValuePattern, TreeScope_Subtree,
    UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId, UIA_ClassNamePropertyId, UIA_ControlTypePropertyId,
    UIA_DocumentControlTypeId, UIA_ExpandCollapsePatternId, UIA_HasKeyboardFocusPropertyId, UIA_HelpTextPropertyId,
    UIA_InvokePatternId, UIA_IsDialogPropertyId, UIA_IsEnabledPropertyId, UIA_IsPasswordPropertyId,
    UIA_LegacyIAccessiblePatternId, UIA_NamePropertyId, UIA_NativeWindowHandlePropertyId, UIA_PROPERTY_ID,
    UIA_ProcessIdPropertyId, UIA_SelectionItemPatternId, UIA_TextPatternId, UIA_TogglePatternId, UIA_ValuePatternId,
    UIA_WindowIsModalPropertyId,
};
use windows::Win32::UI::Accessibility::{
    TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TextUnit_Character,
};
use windows::core::BSTR;

use super::probe;
use crate::uia::{self, Patterns, UiaAct, UiaElement, property};
use crate::winlist;

// The pure module's ids are the SDK's: checked when this compiles for Windows.
const _: () = {
    assert!(UIA_BoundingRectanglePropertyId.0 == property::BOUNDING_RECTANGLE);
    assert!(UIA_ProcessIdPropertyId.0 == property::PROCESS_ID);
    assert!(UIA_ControlTypePropertyId.0 == property::CONTROL_TYPE);
    assert!(UIA_NamePropertyId.0 == property::NAME);
    assert!(UIA_IsEnabledPropertyId.0 == property::IS_ENABLED);
    assert!(UIA_AutomationIdPropertyId.0 == property::AUTOMATION_ID);
    assert!(UIA_HelpTextPropertyId.0 == property::HELP_TEXT);
    assert!(UIA_IsPasswordPropertyId.0 == property::IS_PASSWORD);
    assert!(UIA_ClassNamePropertyId.0 == property::CLASS_NAME);
    assert!(UIA_WindowIsModalPropertyId.0 == property::WINDOW_IS_MODAL);
    assert!(UIA_IsDialogPropertyId.0 == property::IS_DIALOG);
    assert!(UIA_HasKeyboardFocusPropertyId.0 == property::HAS_KEYBOARD_FOCUS);
    assert!(UIA_NativeWindowHandlePropertyId.0 == property::NATIVE_WINDOW_HANDLE);
};

/// Bounds of one read, so a huge app cannot stall the session.
const MAX_NODES: usize = 3000;
const MAX_DEPTH: usize = 40;

fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("uia: {what}: {e}")
}

/// A cached boolean property; false when it is not cached, not supported or
/// not a boolean.
unsafe fn cached_bool(e: &IUIAutomationElement, id: i32) -> bool {
    // SAFETY: a cached read on an element from this thread's UIA client.
    unsafe { e.GetCachedPropertyValue(UIA_PROPERTY_ID(id)) }
        .ok()
        .and_then(|v| bool::try_from(&v).ok())
        .unwrap_or(false)
}

/// `default` when it is not known.
unsafe fn cached_int(e: &IUIAutomationElement, id: i32, default: i32) -> i32 {
    // SAFETY: a cached read on an element from this thread's UIA client.
    unsafe { e.GetCachedPropertyValue(UIA_PROPERTY_ID(id)) }
        .ok()
        .and_then(|v| i32::try_from(&v).ok())
        .unwrap_or(default)
}

/// Chromium builds a page's controls only once somebody asks for them: reads to wait for the first time.
const PAGE_WAITS: u32 = 6;

thread_local! {
    /// For the next request on this thread: making these takes a while, and a page read before is not waited for again.
    static KEPT: std::cell::RefCell<Option<(IUIAutomation, IUIAutomationCacheRequest, HashSet<isize>)>> =
        const { std::cell::RefCell::new(None) };
    static CARET_UIA: std::cell::RefCell<Option<IUIAutomation>> = const { std::cell::RefCell::new(None) };
}

impl Drop for WinAx {
    fn drop(&mut self) {
        let woken = std::mem::take(&mut self.woken);
        KEPT.set(Some((self.uia.clone(), self.cache.clone(), woken)));
    }
}

pub struct WinAx {
    /// Background mode (#747): focus-stealing UIA actions are refused.
    background: bool,
    uia: IUIAutomation,
    cache: IUIAutomationCacheRequest,
    /// Live elements of the last read, indexed by `UiaElement::handle`.
    store: Vec<IUIAutomationElement>,
    last: Vec<UiaElement>,
    /// Chromium windows read before.
    woken: HashSet<isize>,
}

impl WinAx {
    pub fn new(background: bool) -> Result<WinAx, String> {
        if let Some((uia, cache, woken)) = KEPT.take() {
            return Ok(WinAx {
                background,
                uia,
                cache,
                store: Vec::new(),
                last: Vec::new(),
                woken,
            });
        }
        // SAFETY: COM is initialized (MTA) by win::init.
        unsafe {
            let uia: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).map_err(err("CUIAutomation"))?;
            let cache = uia.CreateCacheRequest().map_err(err("cache request"))?;
            for id in property::CACHED {
                cache.AddProperty(UIA_PROPERTY_ID(id)).map_err(err("cache property"))?;
            }
            for id in property::STATE {
                let _ = cache.AddProperty(UIA_PROPERTY_ID(id));
            }
            for id in property::DIALOG {
                // An older system refuses IsDialog: the others still tell a dialog.
                let _ = cache.AddProperty(UIA_PROPERTY_ID(id));
            }
            cache.SetTreeScope(TreeScope_Subtree).map_err(err("tree scope"))?;
            cache
                .SetTreeFilter(&uia.ControlViewCondition().map_err(err("control view"))?)
                .map_err(err("tree filter"))?;
            Ok(WinAx {
                background,
                uia,
                cache,
                store: Vec::new(),
                last: Vec::new(),
                woken: HashSet::new(),
            })
        }
    }

    /// One cached element to the pure struct; its value read only when allowed.
    fn read(&mut self, e: &IUIAutomationElement, under_password: bool, depth: usize) -> Result<UiaElement, String> {
        // SAFETY: cached reads on an element from this thread's UIA client.
        unsafe {
            let control_type = e.CachedControlType().map(|c| c.0).unwrap_or(0); // unknown: "group", never listed as a control
            let is_password = e.CachedIsPassword().map(|b| b.as_bool()).unwrap_or(true); // unknown: treat as secret
            let r = e.CachedBoundingRectangle().unwrap_or_default();
            let mut out = UiaElement {
                handle: self.store.len(),
                control_type,
                name: e.CachedName().map(|s| s.to_string()).unwrap_or_default(),
                automation_id: e.CachedAutomationId().map(|s| s.to_string()).unwrap_or_default(),
                help_text: e.CachedHelpText().map(|s| s.to_string()).unwrap_or_default(),
                is_enabled: e.CachedIsEnabled().map(|b| b.as_bool()).unwrap_or(false),
                is_password,
                has_keyboard_focus: e.CachedHasKeyboardFocus().map(|b| b.as_bool()).unwrap_or(false),
                native_window: e.CachedNativeWindowHandle().map(|h| h.0 as isize).unwrap_or(0),
                process_id: e.CachedProcessId().unwrap_or(0) as u32,
                class_name: e.CachedClassName().map(|s| s.to_string()).unwrap_or_default(),
                is_dialog: cached_bool(e, property::IS_DIALOG),
                is_modal: cached_bool(e, property::WINDOW_IS_MODAL),
                state: uia::state(
                    cached_bool(e, property::IS_SELECTED),
                    cached_int(e, property::TOGGLE_STATE, 2),
                    cached_int(e, property::EXPAND_COLLAPSE_STATE, 3),
                ),
                // Screen rect for now; mapped to frame pixels by `tree`.
                rect: [
                    r.left as i64,
                    r.top as i64,
                    (r.right - r.left) as i64,
                    (r.bottom - r.top) as i64,
                ],
                ..Default::default()
            };
            self.store.push(e.clone());
            if uia::reads_value(control_type, is_password, under_password)
                && let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                && let Ok(v) = p.CurrentValue()
            {
                out.value = Some(uia::clip_value(&v.to_string()));
            }
            if depth < MAX_DEPTH
                && self.store.len() < MAX_NODES
                && let Ok(children) = e.GetCachedChildren()
            {
                let n = children.Length().unwrap_or(0);
                for i in 0..n {
                    if self.store.len() >= MAX_NODES {
                        break;
                    }
                    if let Ok(c) = children.GetElement(i) {
                        let child = self.read(&c, under_password || is_password, depth + 1)?;
                        out.children.push(child);
                    }
                }
            }
            Ok(out)
        }
    }

    fn patterns(e: &IUIAutomationElement) -> Patterns {
        // SAFETY: pattern queries on a live element; failures mean "not supported".
        unsafe {
            Patterns {
                invoke: e
                    .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    .is_ok(),
                toggle: e
                    .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                    .is_ok(),
                selection_item: e
                    .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                    .is_ok(),
                expand_collapse: e
                    .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
                    .is_ok(),
                value: e
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .is_ok(),
                default_action: e
                    .GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId)
                    .and_then(|p| p.CurrentDefaultAction())
                    .is_ok_and(|a| !a.is_empty()),
            }
        }
    }
}

/// Up to `n` characters just before the text cursor of an app. Not the whole
/// document: after an edit Word needs seconds to list that.
pub fn text_before_caret(pid: u32, n: i32) -> Option<String> {
    // SAFETY: as in `document_text`.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let uia: IUIAutomation = CARET_UIA.with_borrow_mut(|slot| {
            if slot.is_none() {
                *slot = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok();
            }
            slot.clone()
        })?;
        let e = uia.GetFocusedElement().ok()?;
        if e.CurrentProcessId().ok()? as u32 != pid || e.CurrentIsPassword().map_or(true, |p| p.as_bool()) {
            return None;
        }
        let p = e
            .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            .ok()?;
        let caret = p.GetSelection().ok()?.GetElement(0).ok()?;
        caret
            .MoveEndpointByRange(TextPatternRangeEndpoint_Start, &caret, TextPatternRangeEndpoint_End)
            .ok()?;
        caret
            .MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -n)
            .ok()?;
        Some(caret.GetText(-1).ok()?.to_string())
    }
}

/// All the text of the page or document in a window, also what is scrolled out
/// of sight, up to `max` characters. The clipboard and the selection stay as they are.
pub fn document_text(hwnd: isize, max: i32) -> Result<String, String> {
    let h = probe::hwnd(hwnd);
    let exe = probe::image_path(probe::owner_of(h).0).unwrap_or_default();
    if is_password_manager(&exe, &probe::title(hwnd)) {
        return Err("a password manager is never read".into());
    }
    // SAFETY: COM is started for this thread first; reads on elements of this thread's UIA client.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let uia: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).map_err(err("CUIAutomation"))?;
        let documents = uia
            .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_DocumentControlTypeId.0))
            .map_err(err("condition"))?;
        for wait in 0..PAGE_WAITS {
            if wait > 0 {
                std::thread::sleep(Duration::from_millis(250));
            }
            let found = uia
                .ElementFromHandle(h)
                .and_then(|root| root.FindAll(TreeScope_Subtree, &documents))
                .map_err(err("documents"))?;
            let text = (0..found.Length().unwrap_or(0))
                .filter_map(|i| {
                    let e = found.GetElement(i).ok()?;
                    if e.CurrentIsPassword().map_or(true, |p| p.as_bool()) {
                        return None;
                    }
                    let p = e
                        .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
                        .ok()?;
                    Some(p.DocumentRange().ok()?.GetText(max).ok()?.to_string())
                })
                // A page can hold small documents, such as an advertisement.
                .max_by_key(String::len)
                .unwrap_or_default();
            if !text.trim().is_empty() {
                return Ok(text);
            }
        }
    }
    Err("this window gives no text".into())
}

/// Count the web view inside the target's window as the target's.
fn adopt_web_views(e: &mut UiaElement, app: u32, seen: &mut HashMap<u32, bool>) {
    let pid = e.process_id;
    let web = || probe::image_path(pid).is_some_and(|p| uia::is_web_view(&p));
    if pid != app && *seen.entry(pid).or_insert_with(web) {
        e.process_id = app;
    }
    for c in &mut e.children {
        adopt_web_views(c, app, seen);
    }
}

fn map_rects(e: &mut UiaElement, region: [f64; 4], frame: [u32; 2]) {
    let r = e.rect;
    e.rect = uia::frame_rect([r[0] as f64, r[1] as f64, r[2] as f64, r[3] as f64], region, frame);
    for c in &mut e.children {
        map_rects(c, region, frame);
    }
}

impl Accessibility for WinAx {
    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String> {
        self.store.clear();
        self.last.clear();
        if probe::start_time(target.pid) != Some(target.start_time) {
            return Err("uia: the target app exited".into());
        }
        // Only the target's own top-level windows: no other process is read.
        // File Explorer's desktop and taskbars are left out (winlist::ax_windows).
        let windows = probe::windows();
        // A password manager is black in the picture; its controls stay out too.
        let exe = probe::image_path(target.pid).unwrap_or_default();
        let classes: Vec<(isize, String)> = winlist::paint_order(&windows, target)
            .into_iter()
            .rev()
            .filter(|(hwnd, _)| !is_password_manager(&exe, &probe::title(*hwnd)))
            .map(|(hwnd, _)| (hwnd, probe::class_name(probe::hwnd(hwnd))))
            .collect();
        let classes: Vec<(isize, &str)> = classes.iter().map(|(h, c)| (*h, c.as_str())).collect();
        let family: Vec<_> = (winlist::ax_windows(&classes).into_iter()).map(probe::family).collect();
        'windows: for hwnd in winlist::with_front(&family) {
            // A Store app is read from its CoreWindow: the frame around it
            // belongs to the frame host, and to_ax drops other processes' nodes.
            let (pid, root) = probe::owner_of(probe::hwnd(hwnd));
            if pid != target.pid {
                continue; // changed owner between the list and the read
            }
            let class = classes.iter().find(|(h, _)| *h == hwnd).map_or("", |(_, c)| c);
            let mut waits =
                if uia::is_chromium(class, &probe::child_classes(probe::hwnd(hwnd))) && self.woken.insert(hwnd) {
                    PAGE_WAITS
                } else {
                    0
                };
            let mut e = loop {
                let before = self.store.len();
                // SAFETY: a window of the target, checked just above.
                let Ok(root) = (unsafe { self.uia.ElementFromHandleBuildCache(probe::hwnd(root), &self.cache) }) else {
                    continue 'windows; // closed between the list and the read
                };
                let e = self.read(&root, false, 0)?;
                if waits == 0 || uia::has_page(&e) {
                    break e;
                }
                waits -= 1;
                self.store.truncate(before);
                std::thread::sleep(Duration::from_millis(250));
            };
            let mut views = HashMap::new();
            adopt_web_views(&mut e, target.pid, &mut views);
            map_rects(&mut e, region, frame);
            self.last.push(e);
        }
        // Keys in Background go to the target's focus window even while
        // another app is in front (UIA then reports no keyboard focus).
        if let Ok(h) = super::input::focus_window(target) {
            for e in &mut self.last {
                uia::mark_focus_window(e, h.0 as isize);
            }
        }
        let start = probe::memo_start_time();
        Ok(self.last.iter().map(|e| uia::to_ax(e, &start)).collect())
    }

    fn verify(
        &mut self,
        target: TargetBinding,
        region: [f64; 4],
        frame: [u32; 2],
        el: &AxElement,
    ) -> Result<AxElement, String> {
        if probe::start_time(target.pid) != Some(target.start_time) {
            return Err("uia: the target app exited".into());
        }
        let exe = probe::image_path(target.pid).unwrap_or_default();
        if winlist::paint_order(&probe::windows(), target)
            .iter()
            .any(|(h, _)| is_password_manager(&exe, &probe::title(*h)))
        {
            return Err("stale_target".into());
        }
        let start = probe::memo_start_time();
        let found = uia::locate(&self.last, el, &start, target).ok_or("stale_target")?;
        let live = self.store.get(found.handle).ok_or("stale_target")?;
        // SAFETY: live property reads on an element from this thread's UIA client.
        let (control_type, is_password, r, live_pid, is_enabled, name, help, id) = unsafe {
            let control_type = live.CurrentControlType().map(|c| c.0).unwrap_or(0);
            let is_password = live.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(true);
            let r = live
                .CurrentBoundingRectangle()
                .map_err(|_| "stale_target".to_string())?;
            let live_pid = live.CurrentProcessId().unwrap_or(0) as u32;
            let is_enabled = live.CurrentIsEnabled().map(|b| b.as_bool()).unwrap_or(false);
            let name = live.CurrentName().map(|s| s.to_string()).unwrap_or_default();
            let help = live.CurrentHelpText().map(|s| s.to_string()).unwrap_or_default();
            let id = live.CurrentAutomationId().map(|s| s.to_string()).unwrap_or_default();
            (control_type, is_password, r, live_pid, is_enabled, name, help, id)
        };
        let same_owner = live_pid == target.pid
            || (live_pid != 0 && probe::image_path(live_pid).is_some_and(|p| uia::is_web_view(&p)));
        if !same_owner || r.right <= r.left || r.bottom <= r.top {
            return Err("stale_target".into());
        }
        let rect = uia::frame_rect(
            [
                r.left as f64,
                r.top as f64,
                (r.right - r.left) as f64,
                (r.bottom - r.top) as f64,
            ],
            region,
            frame,
        );
        let non_empty = |s: &str| (!s.trim().is_empty()).then(|| s.to_string());
        let live_el = if is_password {
            AxElement {
                role: leap_core::privacy::SECURE_ROLE.into(),
                x: rect[0],
                y: rect[1],
                w: rect[2],
                h: rect[3],
                enabled: Some(is_enabled),
                ..Default::default()
            }
        } else {
            AxElement {
                role: uia::role(control_type).into(),
                title: non_empty(&name),
                label: non_empty(&help),
                id: non_empty(&id),
                x: rect[0],
                y: rect[1],
                w: rect[2],
                h: rect[3],
                enabled: Some(is_enabled),
                ..Default::default()
            }
        };
        if !leap_core::backend::same_element(&live_el, el) {
            return Err("stale_target".into());
        }
        Ok(AxElement {
            enabled: Some(is_enabled),
            ..el.clone()
        })
    }

    fn act(&mut self, target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String> {
        let start = probe::memo_start_time();
        let found = uia::locate(&self.last, element, &start, target)
            .ok_or("stale_target")?
            .clone();
        let live = self.store.get(found.handle).ok_or("stale_target")?.clone();
        let mut e = found;
        e.patterns = Self::patterns(&live);
        // The current text, to append to (never read for a password field:
        // plan_act refuses those before anything is read or written).
        let current = if matches!(action, AxAction::Insert(_)) && !e.is_password {
            // SAFETY: ValuePattern on a live, non-password element of the target.
            unsafe {
                let p = live
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .ok();
                if let Some(p) = &p
                    && p.CurrentIsReadOnly().map(|b| b.as_bool()).unwrap_or(true)
                {
                    return Err("bad_command: the field is read-only".into());
                }
                p.and_then(|p| p.CurrentValue().ok()).map(|v| v.to_string())
            }
        } else {
            None
        };
        let act = uia::plan_act(&e, action, current.as_deref(), self.background)?;
        // SAFETY: pattern calls on a live element of the bound target.
        unsafe {
            match &act {
                UiaAct::Invoke => live
                    .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    .and_then(|p| p.Invoke()),
                UiaAct::Toggle => live
                    .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                    .and_then(|p| p.Toggle()),
                UiaAct::Select => live
                    .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                    .and_then(|p| p.Select()),
                UiaAct::Expand => live
                    .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
                    .and_then(|p| p.Expand()),
                UiaAct::DefaultAction => live
                    .GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId)
                    .and_then(|p| p.DoDefaultAction()),
                UiaAct::Focus => live.SetFocus(),
                UiaAct::SetValue { value, focus } => {
                    if *focus {
                        let _ = live.SetFocus();
                    }
                    live.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                        .and_then(|p| p.SetValue(&BSTR::from(value.as_str())))
                }
            }
        }
        .map_err(err("act"))?;
        // Leap: an app can accept SetValue and ignore it. Say so instead of ok.
        if let UiaAct::SetValue { value: want, .. } = &act {
            let plain = |s: &str| s.chars().filter(|c| !matches!(c, '\r' | '\n')).collect::<String>();
            let landed = (0..10).any(|i| {
                std::thread::sleep(std::time::Duration::from_millis(if i == 0 { 0 } else { 30 }));
                // SAFETY: ValuePattern on the live, non-password element just set.
                unsafe { live.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
                    .and_then(|p| unsafe { p.CurrentValue() })
                    .is_ok_and(|v| plain(&v.to_string()) == plain(want))
            });
            if !landed {
                return Err("type_not_verified: the field does not hold the text; look before typing again".into());
            }
        }
        Ok(act.via())
    }
}
