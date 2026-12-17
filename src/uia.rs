//! UI Automation against the Riot Client (a Chromium app).
//!
//! This talks to the exact same COM API (`IUIAutomation` / UIA3) that the C#
//! version used through FlaUI.UIA3 — that's what makes ValuePattern.SetValue
//! work on Riot's React inputs without focusing the window. Other approaches
//! (SendInput, UIA2/MSAA wrappers, WM_SETTEXT) do not reach Chromium's DOM.
//!
//! Each poll takes one *snapshot* of the tree using a cache request, so every
//! node's name/id/type/enabled/rect come back in a single cross-process call
//! instead of one call per property.

use anyhow::{Result, anyhow};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GUITHREADINFO, GetGUIThreadInfo, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible, PostMessageW, WM_CHAR, WM_KEYDOWN, WM_KEYUP,
};
use windows::core::{BOOL, BSTR};
use zeroize::Zeroizing;

pub const BUTTON: i32 = UIA_ButtonControlTypeId.0;
pub const EDIT: i32 = UIA_EditControlTypeId.0;
pub const CHECKBOX: i32 = UIA_CheckBoxControlTypeId.0;
pub const TEXT: i32 = UIA_TextControlTypeId.0;

#[derive(Clone)]
pub struct Node {
    pub el: IUIAutomationElement,
    pub depth: usize,
    pub parent: Option<usize>,
    pub name: String,
    pub aid: String,
    pub ctype: i32,
    pub enabled: bool,
    pub rect: RECT,
}

impl Node {
    pub fn area(&self) -> i64 {
        let w = (self.rect.right - self.rect.left).max(0) as i64;
        let h = (self.rect.bottom - self.rect.top).max(0) as i64;
        w * h
    }
}

pub struct Snapshot {
    pub hwnd: HWND,
    pub nodes: Vec<Node>,
}

impl Snapshot {
    pub fn by_aid(&self, aid: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.aid.eq_ignore_ascii_case(aid))
    }
    pub fn of_type(&self, ctype: i32) -> impl Iterator<Item = &Node> {
        self.nodes.iter().filter(move |n| n.ctype == ctype)
    }
    /// Indices of the direct children of node `i`.
    pub fn children(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        self.nodes
            .iter()
            .enumerate()
            .filter(move |(_, n)| n.parent == Some(i))
            .map(|(j, _)| j)
    }
}

pub struct Uia {
    auto: IUIAutomation,
    walker: IUIAutomationTreeWalker,
    cache: IUIAutomationCacheRequest,
    /// Same properties, but scope = whole subtree: one cross-process call
    /// returns the entire tree.
    subtree: IUIAutomationCacheRequest,
}

const MAX_DEPTH: usize = 40;
const MAX_NODES: usize = 6000;

impl Uia {
    pub fn new() -> Result<Self> {
        unsafe {
            // MTA is what Microsoft recommends for UIA clients; ignore
            // "already initialized" results.
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let auto: IUIAutomation =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            let walker = auto.ControlViewWalker()?;
            let cache = auto.CreateCacheRequest()?;
            for p in [
                UIA_NamePropertyId,
                UIA_AutomationIdPropertyId,
                UIA_ControlTypePropertyId,
                UIA_IsEnabledPropertyId,
                UIA_BoundingRectanglePropertyId,
            ] {
                cache.AddProperty(p)?;
            }
            let subtree = cache.Clone()?;
            subtree.SetTreeScope(TreeScope_Subtree)?;
            Ok(Self {
                auto,
                walker,
                cache,
                subtree,
            })
        }
    }

    /// Top-level window of the Riot Client (owned by a `Riot Client.exe` process).
    pub fn find_riot_window() -> Option<HWND> {
        let pids = crate::process::pids_named("Riot Client.exe");
        if pids.is_empty() {
            return None;
        }
        struct Ctx {
            pids: Vec<u32>,
            best: Option<(HWND, i32)>,
        }
        unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> BOOL {
            unsafe {
                let ctx = &mut *(lp.0 as *mut Ctx);
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                if ctx.pids.contains(&pid) {
                    let mut buf = [0u16; 256];
                    let n = GetWindowTextW(hwnd, &mut buf) as usize;
                    let title = String::from_utf16_lossy(&buf[..n]);
                    let mut score = 0;
                    if title == "Riot Client" {
                        score += 2;
                    }
                    if IsWindowVisible(hwnd).as_bool() {
                        score += 1;
                    }
                    if !title.is_empty() && ctx.best.is_none_or(|(_, s)| score > s) {
                        ctx.best = Some((hwnd, score));
                    }
                }
                BOOL(1)
            }
        }
        let mut ctx = Ctx { pids, best: None };
        unsafe {
            let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut Ctx as isize));
        }
        ctx.best.map(|(h, _)| h)
    }

    /// Whole tree in a single UIA round trip (cached subtree).
    pub fn snapshot_fast(&self, hwnd: HWND) -> Result<Snapshot> {
        let root = unsafe { self.auto.ElementFromHandleBuildCache(hwnd, &self.subtree)? };
        let mut nodes = Vec::with_capacity(1024);
        Self::walk_cached(root, 0, None, &mut nodes);
        Ok(Snapshot { hwnd, nodes })
    }

    fn walk_cached(
        el: IUIAutomationElement,
        depth: usize,
        parent: Option<usize>,
        out: &mut Vec<Node>,
    ) {
        if depth > MAX_DEPTH || out.len() >= MAX_NODES {
            return;
        }
        let idx = out.len();
        out.push(Self::node(&el, depth, parent));
        let Ok(kids) = (unsafe { el.GetCachedChildren() }) else {
            return;
        };
        let n = unsafe { kids.Length() }.unwrap_or(0);
        for i in 0..n {
            if let Ok(c) = unsafe { kids.GetElement(i) } {
                Self::walk_cached(c, depth + 1, Some(idx), out);
            }
        }
    }

    fn node(el: &IUIAutomationElement, depth: usize, parent: Option<usize>) -> Node {
        unsafe {
            Node {
                depth,
                parent,
                name: el
                    .CachedName()
                    .map(|b| String::from_utf16_lossy(&b))
                    .unwrap_or_default(),
                aid: el
                    .CachedAutomationId()
                    .map(|b| String::from_utf16_lossy(&b))
                    .unwrap_or_default(),
                ctype: el.CachedControlType().map(|c| c.0).unwrap_or(0),
                enabled: el.CachedIsEnabled().map(|b| b.as_bool()).unwrap_or(false),
                rect: el.CachedBoundingRectangle().unwrap_or_default(),
                el: el.clone(),
            }
        }
    }

    /// Node-by-node walk (one round trip per node).
    pub fn snapshot_walk(&self, hwnd: HWND) -> Result<Snapshot> {
        let root = unsafe { self.auto.ElementFromHandleBuildCache(hwnd, &self.cache)? };
        let mut nodes = Vec::with_capacity(512);
        self.walk(root, 0, None, &mut nodes);
        Ok(Snapshot { hwnd, nodes })
    }

    /// Fast single-call snapshot; falls back to the node-by-node walk if the
    /// cached tree looks truncated (Chromium can expose content lazily).
    pub fn snapshot(&self, hwnd: HWND) -> Result<Snapshot> {
        match self.snapshot_fast(hwnd) {
            Ok(s) if s.nodes.len() >= 40 => Ok(s),
            fast => {
                let walk = self.snapshot_walk(hwnd)?;
                Ok(match fast {
                    Ok(f) if f.nodes.len() >= walk.nodes.len() => f,
                    _ => walk,
                })
            }
        }
    }

    fn walk(
        &self,
        el: IUIAutomationElement,
        depth: usize,
        parent: Option<usize>,
        out: &mut Vec<Node>,
    ) {
        if depth > MAX_DEPTH || out.len() >= MAX_NODES {
            return;
        }
        let idx = out.len();
        out.push(Self::node(&el, depth, parent));
        let mut child = unsafe {
            self.walker
                .GetFirstChildElementBuildCache(&el, &self.cache)
                .ok()
        };
        while let Some(c) = child {
            self.walk(c.clone(), depth + 1, Some(idx), out);
            if out.len() >= MAX_NODES {
                return;
            }
            child = unsafe {
                self.walker
                    .GetNextSiblingElementBuildCache(&c, &self.cache)
                    .ok()
            };
        }
    }
}

// ── Element actions ────────────────────────────────────────────────────────

/// Sets an edit's value via ValuePattern — no keyboard, no focus stealing.
pub fn set_value(el: &IUIAutomationElement, value: &str) -> Result<()> {
    let wide: Zeroizing<Vec<u16>> = Zeroizing::new(value.encode_utf16().collect());
    // UIA marshals the value as a BSTR; it's freed right after the call.
    let b = BSTR::from_wide(&wide);
    unsafe {
        let vp: IUIAutomationValuePattern = el.GetCurrentPatternAs(UIA_ValuePatternId)?;
        vp.SetValue(&b)?;
    }
    Ok(())
}

pub fn value(el: &IUIAutomationElement) -> Option<String> {
    unsafe {
        let vp: IUIAutomationValuePattern = el.GetCurrentPatternAs(UIA_ValuePatternId).ok()?;
        vp.CurrentValue().ok().map(|b| String::from_utf16_lossy(&b))
    }
}

pub fn default_action(el: &IUIAutomationElement) -> String {
    unsafe {
        el.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
            UIA_LegacyIAccessiblePatternId,
        )
        .and_then(|p| p.CurrentDefaultAction())
        .map(|b| String::from_utf16_lossy(&b))
        .unwrap_or_default()
    }
}

/// Invoke → LegacyIAccessible default action. Never moves the mouse.
pub fn invoke(el: &IUIAutomationElement) -> Result<()> {
    unsafe {
        if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            && p.Invoke().is_ok()
        {
            return Ok(());
        }
        let p: IUIAutomationLegacyIAccessiblePattern =
            el.GetCurrentPatternAs(UIA_LegacyIAccessiblePatternId)?;
        p.DoDefaultAction()?;
    }
    Ok(())
}

pub fn is_checked(el: &IUIAutomationElement) -> Option<bool> {
    unsafe {
        let p: IUIAutomationTogglePattern = el.GetCurrentPatternAs(UIA_TogglePatternId).ok()?;
        p.CurrentToggleState().ok().map(|s| s == ToggleState_On)
    }
}

pub fn toggle(el: &IUIAutomationElement) -> Result<()> {
    unsafe {
        if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId) {
            p.Toggle()?;
            return Ok(());
        }
    }
    invoke(el)
}

pub fn focus(el: &IUIAutomationElement) -> Result<()> {
    unsafe { el.SetFocus().map_err(|e| anyhow!(e)) }
}

// ── Background keyboard input ──────────────────────────────────────────────

fn focused_child(top: HWND) -> HWND {
    unsafe {
        let tid = GetWindowThreadProcessId(top, None);
        let mut gti = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if GetGUIThreadInfo(tid, &mut gti).is_ok() && !gti.hwndFocus.is_invalid() {
            gti.hwndFocus
        } else {
            top
        }
    }
}

/// Posts Enter to the window's focused child HWND (Chromium's render widget)
/// without activating the window.
pub fn post_enter(top: HWND) {
    let target = focused_child(top);
    unsafe {
        let _ = PostMessageW(Some(target), WM_KEYDOWN, WPARAM(0x0D), LPARAM(0x001C_0001));
        let _ = PostMessageW(Some(target), WM_CHAR, WPARAM(0x0D), LPARAM(0x001C_0001));
        let _ = PostMessageW(
            Some(target),
            WM_KEYUP,
            WPARAM(0x0D),
            LPARAM(0xC01C_0001u32 as isize),
        );
    }
}

/// Types text as WM_CHAR messages into the focused widget (background-safe).
pub fn post_chars(top: HWND, text: &str) {
    let target = focused_child(top);
    for u in text.encode_utf16() {
        unsafe {
            let _ = PostMessageW(Some(target), WM_CHAR, WPARAM(u as usize), LPARAM(1));
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
}

// ── Diagnostics ────────────────────────────────────────────────────────────

pub fn control_type_name(id: i32) -> &'static str {
    match id {
        50000 => "Button",
        50001 => "Calendar",
        50002 => "CheckBox",
        50003 => "ComboBox",
        50004 => "Edit",
        50005 => "Hyperlink",
        50006 => "Image",
        50007 => "ListItem",
        50008 => "List",
        50011 => "MenuItem",
        50012 => "ProgressBar",
        50013 => "RadioButton",
        50015 => "Slider",
        50018 => "Tab",
        50019 => "TabItem",
        50020 => "Text",
        50025 => "Custom",
        50026 => "Group",
        50028 => "DataGrid",
        50029 => "DataItem",
        50030 => "Document",
        50032 => "Window",
        50033 => "Pane",
        50036 => "Table",
        _ => "Other",
    }
}

/// Human-readable tree for debug.log. Never includes Edit values (so no
/// usernames, passwords or 2FA codes end up in logs).
pub fn format_tree(snap: &Snapshot, reason: &str) -> String {
    let mut s = String::new();
    s.push_str("\n════════════════════════════════════════════════════════════\n");
    s.push_str(&format!("  Riot Client UI tree — reason: {reason}\n"));
    s.push_str(&format!(
        "  Time: {}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
    ));
    s.push_str("════════════════════════════════════════════════════════════\n");
    for n in &snap.nodes {
        s.push_str(&"  ".repeat(n.depth));
        s.push_str(&format!("[{}]", control_type_name(n.ctype)));
        if !n.name.is_empty() {
            let name = if n.name.contains('@') {
                "<redacted email>".to_string()
            } else {
                n.name.replace('\n', "\\n")
            };
            s.push_str(&format!(" Name=\"{name}\""));
        }
        if !n.aid.is_empty() {
            s.push_str(&format!(" AutomationId=\"{}\"", n.aid));
        }
        s.push_str(&format!(" IsEnabled={}", n.enabled));
        let r = n.rect;
        s.push_str(&format!(
            " Rect=({},{} {}x{})\n",
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top
        ));
    }
    s.push_str(&format!(
        "════════════════════ end UI tree ({reason}) ════════════════════\n\n"
    ));
    s
}
