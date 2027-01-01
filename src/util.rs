//! Small utilities shared by the rest of Rushcord: string conversion, logging,
//! URL policy, shell integration and startup registration.

use std::{
    env,
    ffi::c_void,
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, OnceLock,
    },
    time::Instant,
};

use windows::{
    core::{w, BOOL, PCWSTR, PWSTR},
    Win32::{
        Foundation::{
            GetLastError, SetLastError, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS,
            HINSTANCE, HWND, LPARAM, WPARAM,
        },
        System::{
            Com::CoTaskMemFree,
            LibraryLoader::GetModuleHandleW,
            Registry::{
                RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ,
                RRF_RT_REG_SZ,
            },
            Threading::{CreateMutexW, Sleep},
        },
        UI::{
            Shell::ShellExecuteW,
            WindowsAndMessaging::{
                EnumWindows, GetClassNameW, LoadImageW, PostMessageW, HICON, IMAGE_ICON,
                LR_DEFAULTCOLOR, MB_ICONERROR, MB_OK, MB_OKCANCEL, MB_SETFOREGROUND, IDOK,
                SW_SHOWNORMAL, WM_APP,
            },
        },
    },
};

pub const APP_NAME: &str = "Rushcord";
pub const DEFAULT_URL: &str = "https://discord.com/app";

pub const WM_APP_TRAY: u32 = WM_APP + 1;
pub const WM_APP_SHOW: u32 = WM_APP + 2;
pub const WM_APP_RELOAD: u32 = WM_APP + 3;
pub const WM_APP_BROWSER_EXITED: u32 = WM_APP + 4;

pub const COLORREF_DARK_BG: u32 = 0x0022_1f1e; // #1F1E22-ish Discord dark gray (0x00BBGGRR)

static START: OnceLock<Instant> = OnceLock::new();
static LOG: OnceLock<Mutex<Option<fs::File>>> = OnceLock::new();
static DEV_MODE: AtomicBool = AtomicBool::new(false);
static NO_EXTERNAL: AtomicBool = AtomicBool::new(false);

/// Parsed command-line options.
#[derive(Clone, Debug)]
pub struct Args {
    pub initial_url: String,
    pub debug: bool,
    pub no_external: bool,
    pub autostart: bool,
    pub dev_mode: bool,
    pub log_path: PathBuf,
    pub config_path: PathBuf,
    pub user_data_dir: PathBuf,
}

impl Args {
    pub fn parse() -> Self {
        let mut initial_url = DEFAULT_URL.to_string();
        let mut debug = false;
        let mut no_external = false;
        let mut autostart = false;
        let mut log_path: Option<PathBuf> = None;
        let mut config_path: Option<PathBuf> = None;
        let mut user_data_dir: Option<PathBuf> = None;

        let mut it = env::args().skip(1);
        while let Some(arg) = it.next() {
            if arg == "--debug" {
                debug = true;
            } else if arg == "--no-external" {
                no_external = true;
            } else if arg == "--autostart" {
                // Written into the Run key by "Start with Windows": begin
                // quietly in the tray instead of popping a window at logon.
                autostart = true;
            } else if let Some(v) = arg.strip_prefix("--url=") {
                initial_url = v.to_string();
            } else if arg == "--url" {
                if let Some(v) = it.next() {
                    initial_url = v;
                }
            } else if let Some(v) = arg.strip_prefix("--log=") {
                log_path = Some(PathBuf::from(v));
            } else if let Some(v) = arg.strip_prefix("--config=") {
                config_path = Some(PathBuf::from(v));
            } else if let Some(v) = arg
                .strip_prefix("--user-data-dir=")
                .or_else(|| arg.strip_prefix("--profile-dir="))
            {
                user_data_dir = Some(PathBuf::from(v));
            }
        }

        // Only Discord or a local development page may be used as the startup URL.
        if !is_allowed_start_url(&initial_url) {
            initial_url = DEFAULT_URL.to_string();
        }
        let dev_mode = is_localhost_uri(&initial_url);

        let title = if debug { "rushcord-debug.log" } else { "rushcord.log" };
        let base_local = local_app_data().join(APP_NAME);
        Args {
            initial_url,
            debug,
            no_external,
            autostart,
            dev_mode,
            log_path: log_path.unwrap_or_else(|| base_local.join(title)),
            config_path: config_path.unwrap_or_else(|| roaming_app_data().join(APP_NAME).join("config.ini")),
            user_data_dir: user_data_dir.unwrap_or_else(|| base_local.join("WebView2")),
        }
    }
}

pub fn local_app_data() -> PathBuf {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(env::temp_dir)
}

pub fn roaming_app_data() -> PathBuf {
    env::var_os("APPDATA")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| local_app_data())
}

// ---------------------------------------------------------------------------
// String helpers
// ---------------------------------------------------------------------------

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Copies a NUL-terminated UTF-16 string produced by COM into a Rust `String`
/// and frees the COM allocation.
pub fn take_pwstr(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe {
        let mut len = 0usize;
        while *p.0.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(p.0, len);
        let out = String::from_utf16_lossy(slice);
        CoTaskMemFree(Some(p.0 as *const c_void));
        out
    }
}

pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        s.chars().take(max_chars).collect()
    }
}

/// Writes `s` into a fixed-size UTF-16 buffer, always leaving a terminating NUL.
pub fn fill_wide<const N: usize>(s: &str, buf: &mut [u16; N]) {
    buf.fill(0);
    for (dst, ch) in buf.iter_mut().zip(s.encode_utf16().take(N.saturating_sub(1))) {
        *dst = ch;
    }
}

pub fn clamp_i32(v: i32, lo: i32, hi: i32) -> i32 {
    if hi < lo {
        lo
    } else {
        v.max(lo).min(hi)
    }
}

// ---------------------------------------------------------------------------
// Logging
// ---------------------------------------------------------------------------

pub fn init_log(path: &PathBuf) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let file = OpenOptions::new().create(true).append(true).open(path).ok();
    let _ = LOG.get_or_init(|| Mutex::new(None));
    if let Some(lock) = LOG.get() {
        if let Ok(mut guard) = lock.lock() {
            *guard = file;
        }
    }
    let _ = START.get_or_init(Instant::now);
}

pub fn log(msg: impl AsRef<str>) {
    let Some(lock) = LOG.get() else {
        return;
    };
    let start = START.get_or_init(Instant::now);
    let line = format!("[{:8.3}] {}\r\n", start.elapsed().as_secs_f64(), msg.as_ref());
    if let Ok(mut guard) = lock.lock() {
        if let Some(file) = guard.as_mut() {
            let _ = file.write_all(line.as_bytes());
            let _ = file.flush();
        }
    }
}

// ---------------------------------------------------------------------------
// Feature switches from the command line
// ---------------------------------------------------------------------------

pub fn set_dev_mode(v: bool) {
    DEV_MODE.store(v, Ordering::Relaxed);
}

pub fn dev_mode() -> bool {
    DEV_MODE.load(Ordering::Relaxed)
}

pub fn set_no_external(v: bool) {
    NO_EXTERNAL.store(v, Ordering::Relaxed);
}

pub fn no_external() -> bool {
    NO_EXTERNAL.load(Ordering::Relaxed)
}

// ---------------------------------------------------------------------------
// URL policy
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct ParsedUri {
    pub scheme: String,
    pub host: String,
}

/// Minimal HTTP(S) URI parser. We only need the scheme and host for policy
/// decisions, so this deliberately avoids pulling in a full URL crate.
pub fn parse_http_uri(uri: &str) -> Option<ParsedUri> {
    let uri = uri.trim();
    let (scheme, rest) = uri.split_once(':')?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let rest = rest.strip_prefix("//")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return None;
    }
    let hostport = authority.rsplit('@').next().unwrap_or(authority);
    let (host, port_str) = if let Some(after_bracket) = hostport.strip_prefix('[') {
        let (h, tail) = after_bracket.split_once(']')?;
        (h.to_ascii_lowercase(), tail.strip_prefix(':'))
    } else if let Some((h, p)) = hostport.rsplit_once(':') {
        // A colon can only be a port separator when what follows is numeric.
        if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) {
            (h.trim_end_matches('.').to_ascii_lowercase(), Some(p))
        } else {
            (hostport.trim_end_matches('.').to_ascii_lowercase(), None)
        }
    } else {
        (hostport.trim_end_matches('.').to_ascii_lowercase(), None)
    };
    if host.is_empty() {
        return None;
    }
    let _ = port_str;
    Some(ParsedUri { scheme, host })
}

fn host_matches(host: &str, domains: &[&str]) -> bool {
    domains.iter().any(|d| {
        host == *d || (host.len() > d.len() && host.ends_with(d) && host.as_bytes()[host.len() - d.len() - 1] == b'.')
    })
}

const DISCORD_DOMAINS: &[&str] = &[
    "discord.com",
    "discordapp.com",
    "discord.gg",
    "discord.media",
    "discordcdn.com",
    "discordapp.net",
    "discord.co",
    "discord.new",
    "discord.gift",
    "discord.games",
    "discord.store",
    "discordmerch.com",
    "discordpartners.com",
    "discord.dev",
    "discordapp.io",
];

// Hosts used for OAuth / account connections that open in a popup. Entries
// match the domain itself and its subdomains.
const AUTH_DOMAINS: &[&str] = &[
    "accounts.google.com",
    "accounts.youtube.com",
    "appleid.apple.com",
    "idmsa.apple.com",
    "facebook.com",
    "messenger.com",
    "login.live.com",
    "login.microsoftonline.com",
    "github.com",
    "twitter.com",
    "x.com",
    "steampowered.com",
    "spotify.com",
    "twitch.tv",
    "reddit.com",
    "epicgames.com",
    "riotgames.com",
    "sony.com",
    "xbox.com",
    "nintendo.com",
    "roblox.com",
    "paypal.com",
    "stripe.com",
    "hcaptcha.com",
    "login.yahoo.com",
    "battle.net",
    "ea.com",
    "ubisoft.com",
    "vk.com",
    "line.me",
];

pub fn is_discord_host(host: &str) -> bool {
    host_matches(host, DISCORD_DOMAINS)
}

pub fn is_auth_host(host: &str) -> bool {
    host_matches(host, AUTH_DOMAINS)
}

pub fn is_localhost_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

pub fn is_localhost_uri(uri: &str) -> bool {
    parse_http_uri(uri).is_some_and(|u| is_localhost_host(&u.host))
}

/// Whether the URI may be loaded as the initial page.
pub fn is_allowed_start_url(uri: &str) -> bool {
    match parse_http_uri(uri) {
        Some(u) => {
            (u.scheme == "https" && is_discord_host(&u.host))
                || is_localhost_host(&u.host)
        }
        None => false,
    }
}

/// Top-level navigations in the main window: Discord and (in dev mode) local
/// test pages stay inside the app; everything else is opened externally.
pub fn is_main_navigation_allowed(uri: &str) -> bool {
    let uri = uri.trim();
    if uri.eq_ignore_ascii_case("about:blank") || uri.to_ascii_lowercase().starts_with("chrome-error://") {
        return true;
    }
    match parse_http_uri(uri) {
        Some(u) => {
            is_discord_host(&u.host)
                || (dev_mode() && is_localhost_host(&u.host))
        }
        None => false,
    }
}

/// Targets that may be opened in an in-app popup window.
pub fn is_popup_target_allowed(uri: &str) -> bool {
    let uri = uri.trim();
    if uri.eq_ignore_ascii_case("about:blank") {
        return true;
    }
    match parse_http_uri(uri) {
        Some(u) => {
            is_discord_host(&u.host)
                || is_auth_host(&u.host)
                || (dev_mode() && is_localhost_host(&u.host))
        }
        None => false,
    }
}

/// Navigations inside a popup (OAuth redirects, etc.).
pub fn is_popup_navigation_allowed(uri: &str) -> bool {
    let uri = uri.trim();
    if uri.to_ascii_lowercase().starts_with("chrome-error://") {
        return true;
    }
    is_popup_target_allowed(uri)
}

/// Origins that are granted sensitive WebView2 permissions. Only Discord
/// itself (and localhost in dev mode) qualifies.
pub fn is_trusted_permission_origin(uri: &str) -> bool {
    match parse_http_uri(uri) {
        Some(u) => is_discord_host(&u.host) || (dev_mode() && is_localhost_host(&u.host)),
        None => false,
    }
}

fn is_external_scheme(uri: &str) -> bool {
    let Some((scheme, rest)) = uri.split_once(':') else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https" | "mailto" | "tel")
}

/// Opens a URL with the user's default browser / mail client.
pub fn open_external(url: &str) -> bool {
    if !is_external_scheme(url) {
        log(format!("external: refusing unsupported URI {url:?}"));
        return false;
    }
    if no_external() {
        log(format!("external (disabled by --no-external): {url}"));
        return false;
    }
    let op = wide("open");
    let target = wide(url);
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR::from_raw(op.as_ptr()),
            PCWSTR::from_raw(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let ok = (result.0 as isize) > 32;
    log(format!("external: ShellExecuteW -> {ok} for {url}"));
    ok
}

// ---------------------------------------------------------------------------
// Win32 helpers
// ---------------------------------------------------------------------------

pub fn message_box(title: &str, text: &str, flags: u32) {
    use windows::Win32::UI::WindowsAndMessaging::MessageBoxW;
    let t = wide(title);
    let x = wide(text);
    unsafe {
        MessageBoxW(
            None,
            PCWSTR::from_raw(x.as_ptr()),
            PCWSTR::from_raw(t.as_ptr()),
            windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_STYLE(flags | MB_SETFOREGROUND.0),
        );
    }
}

pub fn message_box_error(title: &str, text: &str) {
    message_box(title, text, MB_OK.0 | MB_ICONERROR.0);
}

/// Returns true if the user clicked OK.
pub fn message_box_ok_cancel(title: &str, text: &str) -> bool {
    let t = wide(title);
    let x = wide(text);
    let r = unsafe {
        windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
            None,
            PCWSTR::from_raw(x.as_ptr()),
            PCWSTR::from_raw(t.as_ptr()),
            MB_OKCANCEL | MB_ICONERROR | MB_SETFOREGROUND,
        )
    };
    r == IDOK
}

/// Loads the application icon resource (ID 1) at the requested size.
pub fn load_app_icon(cx: i32, cy: i32) -> HICON {
    unsafe {
        let hinst = GetModuleHandleW(None)
            .map(|h| HINSTANCE(h.0))
            .unwrap_or_default();
        match LoadImageW(
            Some(hinst),
            PCWSTR::from_raw(1 as *const u16),
            IMAGE_ICON,
            cx,
            cy,
            LR_DEFAULTCOLOR,
        ) {
            Ok(h) => HICON(h.0),
            Err(_) => HICON::default(),
        }
    }
}

// ---------------------------------------------------------------------------
// Start with Windows (HKCU Run key)
// ---------------------------------------------------------------------------

const RUN_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("Rushcord");

pub fn is_startup_enabled() -> bool {
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_SUBKEY, RUN_VALUE, RRF_RT_REG_SZ, None, None, None) };
    r == ERROR_SUCCESS
}

pub fn set_startup_enabled(enabled: bool) -> Result<(), String> {
    if enabled {
        let exe = env::current_exe().map_err(|e| format!("cannot resolve executable path: {e}"))?;
        let cmd = format!("\"{}\" --autostart", exe.display());
        let data = wide(&cmd);
        let r = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_SUBKEY,
                RUN_VALUE,
                REG_SZ.0,
                Some(data.as_ptr() as *const c_void),
                (data.len() * std::mem::size_of::<u16>()) as u32,
            )
        };
        if r == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!("RegSetKeyValueW failed (error {})", r.0))
        }
    } else {
        let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_SUBKEY, RUN_VALUE) };
        if r == ERROR_SUCCESS || r == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!("RegDeleteKeyValueW failed (error {})", r.0))
        }
    }
}

/// Keeps the Run entry pointing at the current location of the executable.
pub fn refresh_startup_entry() {
    if is_startup_enabled() {
        match set_startup_enabled(true) {
            Ok(()) => log("startup: refreshed Run entry"),
            Err(e) => log(format!("startup: failed to refresh Run entry: {e}")),
        }
    }
}

// ---------------------------------------------------------------------------
// Single instance
// ---------------------------------------------------------------------------

const MUTEX_NAME: PCWSTR = w!("Local\\Rushcord.SingleInstance");

/// Acquires the single-instance mutex. Returns `None` when another Rushcord is
/// already running.
pub fn acquire_single_instance() -> Option<windows::Win32::Foundation::HANDLE> {
    unsafe {
        SetLastError(ERROR_SUCCESS);
        match CreateMutexW(None, false, MUTEX_NAME) {
            Ok(handle) => {
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    None
                } else {
                    Some(handle)
                }
            }
            Err(e) => {
                // If the mutex cannot be created for an unexpected reason, do
                // not prevent the app from starting.
                log(format!("single-instance: CreateMutexW failed: {e}"));
                Some(windows::Win32::Foundation::HANDLE::default())
            }
        }
    }
}

unsafe extern "system" fn signal_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let mut class_buf = [0u16; 64];
    let len = GetClassNameW(hwnd, &mut class_buf);
    if len > 0 && len < class_buf.len() as i32 {
        let class = String::from_utf16_lossy(&class_buf[..len as usize]);
        if class == "Rushcord.MainWindow" {
            // Main window (and possibly popups, which ignore the message). The
            // main window handles WM_APP_SHOW by restoring and focusing itself.
            let _ = PostMessageW(Some(hwnd), WM_APP_SHOW, WPARAM(0), LPARAM(0));
            if lparam.0 != 0 {
                *(lparam.0 as *mut bool) = true;
            }
        }
    }
    BOOL(1)
}

/// Asks the already running instance to show its window. All top-level
/// Rushcord windows are notified because popups share the main window class.
pub fn signal_existing_instance() -> bool {
    unsafe {
        for _ in 0..80 {
            let mut found = false;
            let _ = EnumWindows(
                Some(signal_window_proc),
                LPARAM(&mut found as *mut bool as isize),
            );
            if found {
                return true;
            }
            Sleep(50);
        }
    }
    false
}
