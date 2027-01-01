//! System tray icon, balloon notifications and the tray context menu.

use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{HWND, LPARAM, POINT, WPARAM},
        System::Threading::Sleep,
        UI::{
            Shell::{
                Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_REALTIME, NIF_TIP,
                NIIF_LARGE_ICON, NIIF_NONE, NIIF_NOSOUND, NIIF_USER, NIM_ADD, NIM_DELETE,
                NIM_MODIFY, NOTIFYICONDATAW,
            },
            WindowsAndMessaging::{
                AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, PostMessageW,
                SetForegroundWindow, SetMenuDefaultItem, TrackPopupMenuEx, HICON,
                MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
                TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_NULL,
            },
        },
    },
};

use crate::util;

pub const ICON_ID: u32 = 1;

const CMD_OPEN: u32 = 1001;
const CMD_RELOAD: u32 = 1002;
const CMD_CLOSE_TO_TRAY: u32 = 1003;
const CMD_STARTUP: u32 = 1004;
const CMD_QUIT: u32 = 1010;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    Open,
    Reload,
    ToggleCloseToTray,
    ToggleStartup,
    Quit,
}

impl TrayCommand {
    pub fn from_id(id: u32) -> Option<Self> {
        match id {
            CMD_OPEN => Some(Self::Open),
            CMD_RELOAD => Some(Self::Reload),
            CMD_CLOSE_TO_TRAY => Some(Self::ToggleCloseToTray),
            CMD_STARTUP => Some(Self::ToggleStartup),
            CMD_QUIT => Some(Self::Quit),
            _ => None,
        }
    }
}

fn base_nid(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        uCallbackMessage: util::WM_APP_TRAY,
        ..Default::default()
    }
}

/// Adds the tray icon. Returns `false` if the shell did not accept it.
pub fn add(hwnd: HWND, hicon: HICON) -> bool {
    let mut nid = base_nid(hwnd);
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.hIcon = hicon;
    util::fill_wide("Rushcord", &mut nid.szTip);

    unsafe {
        for attempt in 0..3 {
            if Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                return true;
            }
            if attempt < 2 {
                Sleep(150);
            }
        }
    }
    false
}

pub fn remove(hwnd: HWND) {
    let nid = base_nid(hwnd);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

/// Shows a native tray balloon. Uses NIF_REALTIME so a new notification
/// replaces the current one immediately instead of queuing.
pub fn show_balloon(hwnd: HWND, hicon: HICON, title: &str, body: &str, silent: bool) -> bool {
    let mut nid = base_nid(hwnd);
    nid.uFlags = NIF_INFO | NIF_REALTIME | NIF_ICON;
    nid.hIcon = hicon;
    nid.hBalloonIcon = hicon;

    let title = title.trim();
    let title = if title.is_empty() { "Discord" } else { title };
    let body = body.trim();
    util::fill_wide(&util::truncate_chars(title, 62), &mut nid.szInfoTitle);
    util::fill_wide(&util::truncate_chars(body, 250), &mut nid.szInfo);

    let mut flags = NIIF_USER | NIIF_LARGE_ICON;
    if silent {
        flags |= NIIF_NOSOUND;
    }
    nid.dwInfoFlags = flags;

    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool() }
}

/// Dismisses the tray balloon, if one is visible.
pub fn clear_balloon(hwnd: HWND) {
    let mut nid = base_nid(hwnd);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_NONE;
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn append(menu: windows::Win32::UI::WindowsAndMessaging::HMENU, flags: windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS, id: u32, text: &str) {
    let text = util::wide(text);
    unsafe {
        let _ = AppendMenuW(menu, flags, id as usize, PCWSTR::from_raw(text.as_ptr()));
    }
}

/// Displays the tray context menu at the mouse cursor and returns the chosen
/// command, if any.
pub fn show_menu(hwnd: HWND, close_to_tray: bool, startup_enabled: bool) -> Option<TrayCommand> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;

        append(menu, MF_STRING, CMD_OPEN, "Open Rushcord");
        append(menu, MF_STRING, CMD_RELOAD, "Reload Discord");
        append(menu, MF_SEPARATOR, 0, "");
        append(
            menu,
            MF_STRING | if close_to_tray { MF_CHECKED } else { MF_UNCHECKED },
            CMD_CLOSE_TO_TRAY,
            "Close to Tray",
        );
        append(
            menu,
            MF_STRING | if startup_enabled { MF_CHECKED } else { MF_UNCHECKED },
            CMD_STARTUP,
            "Start with Windows",
        );
        append(menu, MF_SEPARATOR, 0, "");
        append(menu, MF_STRING, CMD_QUIT, "Quit Rushcord");
        let _ = SetMenuDefaultItem(menu, CMD_OPEN, 0);

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);

        let flags = TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY | TPM_BOTTOMALIGN | TPM_LEFTALIGN;
        let result = TrackPopupMenuEx(menu, flags.0, pt.x, pt.y, hwnd, None);
        let _ = DestroyMenu(menu);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));

        TrayCommand::from_id(result.0 as u32)
    }
}
