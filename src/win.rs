//! Small Win32 helpers for the GUI: clipboard, single instance, window
//! activation and the taskbar jump list.

use anyhow::Result;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsIconic, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
};
use windows::core::{HSTRING, Interface, PCWSTR};

pub fn window_title() -> &'static str {
    if crate::paths::test_mode() {
        "League Login (test)"
    } else {
        "League Login"
    }
}

pub fn copy_to_clipboard(text: &str) -> Result<()> {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        OpenClipboard(None)?;
        let _ = EmptyClipboard();
        let h = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2)?;
        let p = GlobalLock(h) as *mut u16;
        std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
        let _ = GlobalUnlock(h);
        const CF_UNICODETEXT: u32 = 13;
        let r = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(h.0)));
        let _ = CloseClipboard();
        r?;
    }
    Ok(())
}

/// Returns false if another instance already holds the app mutex.
/// The handle is intentionally leaked so the mutex lives as long as the process.
pub fn acquire_single_instance() -> bool {
    unsafe {
        let name = if crate::paths::test_mode() {
            "Local\\LeagueLogin.Test"
        } else {
            "Local\\LeagueLogin.SingleInstance"
        };
        let _h = CreateMutexW(None, true, &HSTRING::from(name));
        GetLastError() != ERROR_ALREADY_EXISTS
    }
}

pub fn find_app_window() -> Option<HWND> {
    unsafe { FindWindowW(PCWSTR::null(), &HSTRING::from(window_title())).ok() }
}

pub fn show_and_focus(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(
            hwnd,
            if IsIconic(hwnd).as_bool() {
                SW_RESTORE
            } else {
                SW_SHOW
            },
        );
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Rebuilds the taskbar jump list: one "Log in as <account>" task per account
/// (runs `LeagueLogin.exe --account "<name>"`, same as the C# app).
pub fn update_jump_list(accounts: &[String]) -> Result<()> {
    if crate::paths::test_mode() {
        return Ok(());
    }
    let exe = crate::update::launcher_exe();
    let exe_h = HSTRING::from(exe.as_os_str());
    unsafe {
        let list: ICustomDestinationList =
            CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
        let mut max = 0u32;
        let _removed: IObjectArray = list.BeginList(&mut max)?;
        let coll: IObjectCollection =
            CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
        for acc in accounts.iter().take(max.max(1) as usize) {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&exe_h)?;
            link.SetArguments(&HSTRING::from(format!("--account \"{acc}\"")))?;
            link.SetIconLocation(&exe_h, 0)?;
            link.SetDescription(&HSTRING::from(format!("Log in as {acc}")))?;
            let store: IPropertyStore = link.cast()?;
            let title = PROPVARIANT::from(acc.as_str());
            store.SetValue(
                &windows::Win32::Storage::EnhancedStorage::PKEY_Title,
                &title,
            )?;
            store.Commit()?;
            coll.AddObject(&link)?;
        }
        let arr: IObjectArray = coll.cast()?;
        list.AddUserTasks(&arr)?;
        list.CommitList()?;
    }
    Ok(())
}

/// Reads Unicode text from the clipboard (egui's own clipboard is disabled).
pub fn read_clipboard() -> Option<String> {
    use windows::Win32::System::DataExchange::GetClipboardData;
    use windows::Win32::System::Memory::GlobalSize;
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        OpenClipboard(None).ok()?;
        let out = (|| {
            let h = GetClipboardData(CF_UNICODETEXT).ok()?;
            let hg = windows::Win32::Foundation::HGLOBAL(h.0);
            let p = GlobalLock(hg) as *const u16;
            if p.is_null() {
                return None;
            }
            let max = GlobalSize(hg) / 2;
            let slice = std::slice::from_raw_parts(p, max);
            let len = slice.iter().position(|&c| c == 0).unwrap_or(max);
            let s = String::from_utf16_lossy(&slice[..len]);
            let _ = GlobalUnlock(hg);
            Some(s)
        })();
        let _ = CloseClipboard();
        out
    }
}

/// Windows 11: rounded corners + a subtle border on our borderless window.
/// No-op on Windows 10.
pub fn style_window(hwnd: HWND) {
    use windows::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
    };
    unsafe {
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as _,
            4,
        );
        let border: u32 = 0x004A_2A2A; // COLORREF 0x00BBGGRR → #2A2A4A
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border as *const _ as _, 4);
    }
}

/// Hides `hwnd` if it's visible. Returns true if it had to.
pub fn hide_if_visible(hwnd: HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{IsWindowVisible, SW_HIDE};
    unsafe {
        if IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_HIDE);
            return true;
        }
    }
    false
}

/// Dark popup menus (the tray menu) on Windows 10 1903+ / 11.
///
/// `SetPreferredAppMode` (uxtheme ordinal 135) is undocumented but stable
/// since 1903 and used by Explorer and Windows Terminal; `FlushMenuThemes`
/// (136) applies it to menus already themed. On older builds 135 is
/// `AllowDarkModeForApp(bool)`, where the same call is harmless. Any failure
/// just leaves the light menu.
pub fn enable_dark_menus() {
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::core::{PCSTR, w};
    unsafe {
        let Ok(ux) = LoadLibraryW(w!("uxtheme.dll")) else { return };
        // Ordinals are passed as MAKEINTRESOURCEA(n).
        if let Some(f) = GetProcAddress(ux, PCSTR(135 as *const u8)) {
            let set_mode: extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            set_mode(2); // ForceDark: the app is always dark
        }
        if let Some(f) = GetProcAddress(ux, PCSTR(136 as *const u8)) {
            let flush: extern "system" fn() = std::mem::transmute(f);
            flush();
        }
    }
}
