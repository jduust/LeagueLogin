//! Dev-only UI test driver for League Login's own window (not shipped).
//!
//! Drives the app through UI Automation (egui exposes widgets via AccessKit),
//! so tests never move the real mouse. Commands run in order:
//!
//!   dump                    print the widget tree
//!   click <name>            invoke the first enabled element named <name>
//!   click# <name> <n>       invoke the n-th (0-based) element named <name>
//!   toggle <name>           toggle a checkbox/switch
//!   set <name> <value>      set a text field's value
//!   key <vk-name>           post a key (enter, esc, tab, down, up)
//!   type <text>             post characters to the focused widget
//!   expect <name>           fail unless an element named <name> exists
//!   absent <name>           fail if an element named <name> exists
//!   wait <ms>
//!   shot <file.png>         screenshot of the window
//!
//! Window: "League Login (test)" unless LL_WINDOW is set.

use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use leaguelogin::uia::{self, Snapshot, Uia};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, PostMessageW, SetForegroundWindow, WM_CHAR, WM_KEYDOWN, WM_KEYUP,
};

/// Finds the app window, but only one owned by a dev build (path contains
/// `\LeagueLogin\target\`), never the installed app with the same title.
fn window() -> Result<HWND> {
    use windows::Win32::Foundation::{CloseHandle, LPARAM};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId};
    use windows::core::{BOOL, PWSTR};
    let title = std::env::var("LL_WINDOW").unwrap_or_else(|_| "League Login (test)".into());
    struct Ctx { title: String, found: Option<HWND> }
    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> BOOL {
        let c = unsafe { &mut *(l.0 as *mut Ctx) };
        let mut buf = [0u16; 256];
        let n = unsafe { GetWindowTextW(h, &mut buf) } as usize;
        if String::from_utf16_lossy(&buf[..n]) != c.title {
            return true.into();
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        if let Ok(ph) = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
            let mut path = [0u16; 520];
            let mut len = path.len() as u32;
            let ok = unsafe { QueryFullProcessImageNameW(ph, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len) }.is_ok();
            let _ = unsafe { CloseHandle(ph) };
            let p = String::from_utf16_lossy(&path[..len as usize]).to_lowercase();
            let allowed = std::env::var("LL_ALLOW_PATH").is_ok_and(|a| !a.is_empty() && p.contains(&a.to_lowercase()));
            if ok && (p.contains("\\leaguelogin\\target\\test\\") || p.contains("\\lltest") || allowed) {
                c.found = Some(h);
                return false.into();
            }
        }
        true.into()
    }
    for _ in 0..50 {
        let mut c = Ctx { title: title.clone(), found: None };
        unsafe {
            let _ = EnumWindows(Some(cb), LPARAM(&mut c as *mut _ as isize));
        }
        if let Some(h) = c.found {
            return Ok(h);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    bail!("dev window '{title}' not found")
}

fn find<'a>(s: &'a Snapshot, name: &str, nth: usize) -> Result<&'a uia::Node> {
    s.nodes
        .iter()
        .filter(|n| n.name == name)
        .nth(nth)
        .ok_or_else(|| anyhow!("element '{name}' #{nth} not found"))
}

fn snap(u: &Uia, h: HWND) -> Result<Snapshot> {
    // AccessKit builds its tree lazily; give it a moment after UI changes.
    std::thread::sleep(Duration::from_millis(150));
    u.snapshot_walk(h)
}

fn post_key(h: HWND, vk: usize) {
    unsafe {
        let _ = PostMessageW(Some(h), WM_KEYDOWN, WPARAM(vk), LPARAM(1));
        let _ = PostMessageW(
            Some(h),
            WM_KEYUP,
            WPARAM(vk),
            LPARAM(0xC000_0001u32 as isize),
        );
    }
}

/// Posts a key press the way Windows delivers one: KEYDOWN, CHAR, KEYUP.
fn post_char(h: HWND, c: u16) {
    use windows::Win32::UI::Input::KeyboardAndMouse::VkKeyScanW;
    let vk = (unsafe { VkKeyScanW(c) } as u16 & 0xFF) as usize;
    unsafe {
        let _ = PostMessageW(Some(h), WM_KEYDOWN, WPARAM(vk), LPARAM(1));
        let _ = PostMessageW(Some(h), WM_CHAR, WPARAM(c as usize), LPARAM(1));
        let _ = PostMessageW(
            Some(h),
            WM_KEYUP,
            WPARAM(vk),
            LPARAM(0xC000_0001u32 as isize),
        );
    }
}

fn type_text(h: HWND, t: &str) {
    for c in t.encode_utf16() {
        post_char(h, c);
        std::thread::sleep(Duration::from_millis(8));
    }
    std::thread::sleep(Duration::from_millis(300));
}

fn screenshot(h: HWND, path: &str) -> Result<()> {
    unsafe {
        let _ = SetForegroundWindow(h);
        std::thread::sleep(Duration::from_millis(300));
        let mut r = RECT::default();
        GetWindowRect(h, &mut r)?;
        let (w, ht) = (r.right - r.left, r.bottom - r.top);
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, ht);
        let old = SelectObject(mem, bmp.into());
        // The window's own content, even when other windows cover it
        // (PW_RENDERFULLCONTENT also captures GPU-rendered windows).
        if !windows::Win32::Storage::Xps::PrintWindow(h, mem, windows::Win32::Storage::Xps::PRINT_WINDOW_FLAGS(2)).as_bool() {
            BitBlt(mem, 0, 0, w, ht, Some(screen), r.left, r.top, SRCCOPY)?;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -ht,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * ht * 4) as usize];
        GetDIBits(
            mem,
            bmp,
            0,
            ht as u32,
            Some(buf.as_mut_ptr() as *mut _),
            &mut info,
            DIB_RGB_COLORS,
        );
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }
        image::RgbaImage::from_raw(w as u32, ht as u32, buf)
            .ok_or_else(|| anyhow!("bad image"))?
            .save(path)?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let u = Uia::new()?;
    let h = window()?;
    let mut i = 0;
    let arg = |i: usize| {
        args.get(i)
            .cloned()
            .ok_or_else(|| anyhow!("missing argument"))
    };
    while i < args.len() {
        let cmd = args[i].as_str();
        i += 1;
        match cmd {
            "dump" => {
                let s = snap(&u, h)?;
                for n in &s.nodes {
                    if n.name.is_empty() && n.ctype == 50033 {
                        continue;
                    }
                    let val = if n.ctype == uia::EDIT {
                        uia::value(&n.el).unwrap_or_default()
                    } else {
                        String::new()
                    };
                    println!(
                        "{}[{}] {:?}{}{}",
                        "  ".repeat(n.depth),
                        uia::control_type_name(n.ctype),
                        n.name,
                        if n.enabled { "" } else { " (disabled)" },
                        if val.is_empty() {
                            String::new()
                        } else {
                            format!(" value={val:?}")
                        }
                    );
                }
            }
            "click" | "click#" | "toggle" => {
                let name = arg(i)?;
                i += 1;
                let nth = if cmd == "click#" {
                    let n = arg(i)?.parse()?;
                    i += 1;
                    n
                } else {
                    0
                };
                let s = snap(&u, h)?;
                // Only clickable controls: Button, CheckBox, Hyperlink, MenuItem, ListItem.
                let n = s
                    .nodes
                    .iter()
                    .filter(|n| {
                        n.name == name && [50000, 50002, 50005, 50011, 50007].contains(&n.ctype)
                    })
                    .nth(nth)
                    .ok_or_else(|| anyhow!("clickable '{name}' #{nth} not found"))?;
                if !n.enabled {
                    bail!("'{name}' is disabled");
                }
                uia::invoke(&n.el).map_err(|e| anyhow!("click '{name}': {e}"))?;
                println!("clicked {name:?}");
            }
            "toggle-uia" => {
                let name = arg(i)?;
                i += 1;
                let s = snap(&u, h)?;
                uia::toggle(&find(&s, &name, 0)?.el)?;
                println!("toggled {name:?}");
            }
            "set" => {
                let (name, val) = (arg(i)?, arg(i + 1)?);
                i += 2;
                let s = snap(&u, h)?;
                let n = s
                    .nodes
                    .iter()
                    .find(|n| n.name == name && n.ctype == uia::EDIT)
                    .ok_or_else(|| anyhow!("field '{name}' not found"))?;
                // egui text fields don't implement UIA SetValue: focus via UIA,
                // clear with End + Backspaces, then type.
                uia::focus(&n.el).map_err(|e| anyhow!("focus '{name}': {e}"))?;
                std::thread::sleep(Duration::from_millis(150));
                post_key(h, 0x23); // End
                for _ in 0..40 {
                    post_key(h, 0x08);
                }
                type_text(h, &val);
                println!("set {name:?}");
            }
            "key" => {
                let k = arg(i)?;
                i += 1;
                let vk = match k.as_str() {
                    "enter" => 0x0D,
                    "esc" => 0x1B,
                    "tab" => 0x09,
                    "down" => 0x28,
                    "up" => 0x26,
                    "end" => 0x23,
                    "backspace" => 0x08,
                    other => bail!("unknown key {other}"),
                };
                post_key(h, vk);
            }
            "type" => {
                let t = arg(i)?;
                i += 1;
                type_text(h, &t);
            }
            "expect" | "absent" => {
                let name = arg(i)?;
                i += 1;
                let s = snap(&u, h)?;
                let found = s.nodes.iter().any(|n| n.name == name);
                if found != (cmd == "expect") {
                    bail!("{cmd} '{name}' failed");
                }
                println!("ok: {cmd} {name:?}");
            }
            "wait" => {
                std::thread::sleep(Duration::from_millis(arg(i)?.parse()?));
                i += 1;
            }
            "shot" => {
                let p = arg(i)?;
                i += 1;
                screenshot(h, &p)?;
                println!("shot {p}");
            }
            other => bail!("unknown command {other}"),
        }
    }
    Ok(())
}
