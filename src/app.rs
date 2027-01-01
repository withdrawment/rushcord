//! Rushcord application core: window management, WebView2 hosting, tray
//! integration, notifications and persistence.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::c_void,
    mem::size_of,
    ptr,
    rc::Rc,
};

use webview2_com::{
    AcceleratorKeyPressedEventHandler, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    DocumentTitleChangedEventHandler, NavigationCompletedEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler,
    NotificationCloseRequestedEventHandler, NotificationReceivedEventHandler,
    PermissionRequestedEventHandler, ProcessFailedEventHandler, ScreenCaptureStartingEventHandler,
    WindowCloseRequestedEventHandler,
};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use windows::{
    core::{w, Interface, BOOL, PCWSTR, PWSTR},
    Win32::{
        Foundation::{
            COLORREF, GetLastError, ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT,
            RECT, WPARAM,
        },
        Graphics::{
            Dwm::{
                DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
                DWMWINDOWATTRIBUTE,
            },
            Gdi::{
                CreateSolidBrush, GetMonitorInfoW, MonitorFromPoint, MonitorFromRect,
                MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL,
                MONITOR_DEFAULTTOPRIMARY,
            },
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{GetDpiForSystem, GetDpiForWindow},
            Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE, VK_F11},
            WindowsAndMessaging::{
                BringWindowToTop, CreateWindowExW, DefWindowProcW, DestroyWindow,
                DispatchMessageW, GetClientRect, GetMessageW, GetWindowLongPtrW, GetWindowPlacement,
                GetWindowRect, IsIconic, IsWindowVisible, LoadCursorW, PostMessageW,
                PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow,
                SetWindowLongPtrW, SetWindowPlacement, SetWindowPos, SetWindowTextW, ShowWindow,
                TranslateMessage, HICON, WNDCLASSEXW, WINDOWPLACEMENT, MSG, GWL_EXSTYLE, GWL_STYLE,
                ICON_BIG, ICON_SMALL, IDC_ARROW, SIZE_MINIMIZED, SM_CXICON, SM_CXSMICON, SM_CYICON,
                SM_CYSMICON, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
                SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWMAXIMIZED,
                SW_SHOWNORMAL, WA_INACTIVE, WM_ACTIVATE, WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU,
                WM_DESTROY, WM_DPICHANGED, WM_ENDSESSION, WM_EXITSIZEMOVE, WM_GETMINMAXINFO,
                WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_MOVE, WM_QUERYENDSESSION, WM_RBUTTONUP,
                WM_SETFOCUS, WM_SETICON, WM_SIZE, WS_CLIPCHILDREN, WS_OVERLAPPEDWINDOW, WS_POPUP,
                WS_VISIBLE,
            },
        },
    },
};

use crate::{
    config::{Config, WindowBox},
    tray::{self, TrayCommand},
    util::{self, take_pwstr, wide},
};

// ---------------------------------------------------------------------------
// Application state (single UI thread, interior mutability for re-entrancy)
// ---------------------------------------------------------------------------

struct Popup {
    controller: Option<ICoreWebView2Controller>,
    webview: Option<ICoreWebView2>,
}

struct ActiveNotification {
    id: u64,
    notification: ICoreWebView2Notification,
    close_token: i64,
}

struct FullscreenState {
    style: isize,
    ex_style: isize,
    placement: WINDOWPLACEMENT,
}

pub struct App {
    args: util::Args,
    hwnd: Cell<isize>,
    environment: RefCell<Option<ICoreWebView2Environment>>,
    controller: RefCell<Option<ICoreWebView2Controller>>,
    webview: RefCell<Option<ICoreWebView2>>,
    popups: RefCell<HashMap<isize, Popup>>,
    config: RefCell<Config>,
    browser_version: RefCell<String>,
    icon_big: Cell<isize>,
    icon_small: Cell<isize>,
    tray_added: Cell<bool>,
    active_notification: RefCell<Option<ActiveNotification>>,
    notification_seq: Cell<u64>,
    quitting: Cell<bool>,
    hidden_to_tray: Cell<bool>,
    memory_low: Cell<bool>,
    destroyed: Cell<bool>,
    fullscreen: RefCell<Option<FullscreenState>>,
}

impl App {
    fn new(args: util::Args) -> Self {
        let config = Config::load(args.config_path.clone());
        App {
            args,
            hwnd: Cell::new(0),
            environment: RefCell::new(None),
            controller: RefCell::new(None),
            webview: RefCell::new(None),
            popups: RefCell::new(HashMap::new()),
            config: RefCell::new(config),
            browser_version: RefCell::new(String::new()),
            icon_big: Cell::new(0),
            icon_small: Cell::new(0),
            tray_added: Cell::new(false),
            active_notification: RefCell::new(None),
            notification_seq: Cell::new(0),
            quitting: Cell::new(false),
            hidden_to_tray: Cell::new(false),
            memory_low: Cell::new(false),
            destroyed: Cell::new(false),
            fullscreen: RefCell::new(None),
        }
    }

    fn hwnd(&self) -> HWND {
        HWND(self.hwnd.get() as *mut c_void)
    }

    fn hwnd_raw(&self) -> isize {
        self.hwnd.get()
    }

    fn controller(&self) -> Option<ICoreWebView2Controller> {
        self.controller.borrow().clone()
    }

    fn webview(&self) -> Option<ICoreWebView2> {
        self.webview.borrow().clone()
    }

    fn icon_big(&self) -> HICON {
        HICON(self.icon_big.get() as *mut c_void)
    }

    fn icon_small(&self) -> HICON {
        HICON(self.icon_small.get() as *mut c_void)
    }

    fn popup_controller(&self, key: isize) -> Option<ICoreWebView2Controller> {
        self.popups.borrow().get(&key).and_then(|p| p.controller.clone())
    }

    fn browser_version(&self) -> String {
        self.browser_version.borrow().clone()
    }
}

thread_local! {
    static APP_PTR: Cell<*mut App> = const { Cell::new(ptr::null_mut()) };
}

pub fn init(args: util::Args) {
    let app = Box::into_raw(Box::new(App::new(args)));
    APP_PTR.with(|cell| cell.set(app));
}

fn app_ptr() -> *mut App {
    APP_PTR.with(|cell| cell.get())
}

fn app_exists() -> bool {
    !app_ptr().is_null()
}

pub fn app() -> &'static App {
    let p = app_ptr();
    debug_assert!(!p.is_null(), "app state not initialized");
    unsafe { &*p }
}

// ---------------------------------------------------------------------------
// Window class, creation and placement
// ---------------------------------------------------------------------------

fn scale_for_dpi(dpi: u32) -> f64 {
    (dpi.max(96) as f64) / 96.0
}

fn monitor_info(hmon: windows::Win32::Graphics::Gdi::HMONITOR) -> MONITORINFO {
    let mut mi: MONITORINFO = unsafe { std::mem::zeroed() };
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    unsafe {
        if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let w = windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                windows::Win32::UI::WindowsAndMessaging::SM_CXSCREEN,
            );
            let h = windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                windows::Win32::UI::WindowsAndMessaging::SM_CYSCREEN,
            );
            mi.rcMonitor = RECT { left: 0, top: 0, right: w.max(1), bottom: h.max(1) };
            mi.rcWork = mi.rcMonitor;
        }
    }
    mi
}

fn work_area_for_monitor(hmon: windows::Win32::Graphics::Gdi::HMONITOR) -> RECT {
    monitor_info(hmon).rcWork
}

fn clamp_rect_to_work(rect: RECT, work: RECT) -> RECT {
    let work_w = (work.right - work.left).max(1);
    let work_h = (work.bottom - work.top).max(1);
    let w = (rect.right - rect.left).clamp(1, work_w);
    let h = (rect.bottom - rect.top).clamp(1, work_h);
    let x = util::clamp_i32(rect.left, work.left, work.right - w);
    let y = util::clamp_i32(rect.top, work.top, work.bottom - h);
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

fn default_window_rect() -> RECT {
    let hmon = unsafe { MonitorFromPoint(windows::Win32::Foundation::POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let work = work_area_for_monitor(hmon);
    let scale = scale_for_dpi(unsafe { GetDpiForSystem() });
    let work_w = (work.right - work.left).max(1);
    let work_h = (work.bottom - work.top).max(1);
    let w = ((1280.0 * scale) as i32).min(work_w);
    let h = ((860.0 * scale) as i32).min(work_h);
    let x = work.left + (work_w - w) / 2;
    let y = work.top + (work_h - h) / 2;
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

fn initial_window_rect(saved: &Option<WindowBox>) -> (RECT, bool) {
    if let Some(wb) = saved {
        let w = wb.w;
        let h = wb.h;
        if w >= 320 && h >= 240 {
            let rect = RECT { left: wb.x, top: wb.y, right: wb.x + w, bottom: wb.y + h };
            let hmon = unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONULL) };
            if !hmon.0.is_null() {
                let nearest = unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST) };
                let work = work_area_for_monitor(nearest);
                return (clamp_rect_to_work(rect, work), wb.maximized);
            }
        }
    }
    (default_window_rect(), false)
}

fn apply_dark_titlebar(hwnd: HWND) {
    unsafe {
        let on: i32 = 1;
        let p = &on as *const i32 as *const c_void;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, p, size_of::<i32>() as u32);
        // Attribute 19 is the pre-20H1 name for immersive dark mode.
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(19), p, size_of::<i32>() as u32);

        // Windows 11+: tint the caption and border to match Discord's dark UI.
        let caption: u32 = 0x0022_1f1e; // COLORREF for #1e1f22
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            &caption as *const u32 as *const c_void,
            size_of::<u32>() as u32,
        );
        let text: u32 = 0x00ff_ffff;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWINDOWATTRIBUTE(36), // DWMWA_TEXT_COLOR
            &text as *const u32 as *const c_void,
            size_of::<u32>() as u32,
        );
        let border: u32 = 0x003a_3936;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWINDOWATTRIBUTE(34), // DWMWA_BORDER_COLOR
            &border as *const u32 as *const c_void,
            size_of::<u32>() as u32,
        );
    }
}

/// Registers the window class and creates the main window. When launched via
/// `--autostart` the window is created hidden and Rushcord lives in the tray.
pub fn create_main_window() -> Result<(), String> {
    let a = app();

    let hinstance = unsafe {
        GetModuleHandleW(None)
            .map(|h| HINSTANCE(h.0))
            .map_err(|e| format!("GetModuleHandleW failed: {e}"))?
    };

    let big = util::load_app_icon(
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(SM_CXICON) },
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(SM_CYICON) },
    );
    let small = util::load_app_icon(
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(SM_CXSMICON) },
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(SM_CYSMICON) },
    );
    a.icon_big.set(big.0 as isize);
    a.icon_small.set(small.0 as isize);

    let cursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
    let brush = unsafe { CreateSolidBrush(COLORREF(util::COLORREF_DARK_BG)) };

    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: windows::Win32::UI::WindowsAndMessaging::WNDCLASS_STYLES(0),
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: big,
        hCursor: cursor,
        hbrBackground: brush,
        lpszMenuName: PCWSTR::null(),
        lpszClassName: w!("Rushcord.MainWindow"),
        hIconSm: small,
    };
    let atom = unsafe { RegisterClassExW(&wc) };
    if atom == 0 {
        let err = unsafe { GetLastError() };
        if err != ERROR_CLASS_ALREADY_EXISTS {
            return Err(format!("RegisterClassExW failed (error {})", err.0));
        }
    }

    let (rect, maximized) = {
        let cfg = a.config.borrow();
        initial_window_rect(&cfg.window)
    };

    let hwnd = unsafe {
        CreateWindowExW(
            windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
            w!("Rushcord.MainWindow"),
            w!("Rushcord"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            rect.left,
            rect.top,
            (rect.right - rect.left).max(320),
            (rect.bottom - rect.top).max(240),
            None,
            None,
            Some(hinstance),
            None,
        )
    }
    .map_err(|e| format!("CreateWindowExW failed: {e}"))?;

    a.hwnd.set(hwnd.0 as isize);
    apply_dark_titlebar(hwnd);
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_BIG as usize)),
            Some(LPARAM(big.0 as isize)),
        );
        windows::Win32::UI::WindowsAndMessaging::SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_SMALL as usize)),
            Some(LPARAM(small.0 as isize)),
        );
    }

    // Launched by the "Start with Windows" Run entry: stay in the tray so a
    // logon does not pop a window in the user's face. Clicking the tray icon
    // (or launching Rushcord again) opens the window.
    let start_hidden = a.args.autostart;
    if start_hidden {
        a.hidden_to_tray.set(true);
    } else {
        unsafe {
            let _ = ShowWindow(hwnd, if maximized { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL });
            let _ = SetForegroundWindow(hwnd);
        }
    }

    let tray_ok = tray::add(hwnd, small);
    a.tray_added.set(tray_ok);
    util::log(format!(
        "main window created hwnd=0x{:X} rect=({},{} {}x{}) maximized={} hidden={} tray={}",
        hwnd.0 as usize,
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
        maximized,
        start_hidden,
        tray_ok
    ));
    if !tray_ok {
        util::log("tray: Shell_NotifyIconW(NIM_ADD) failed; close-to-tray will be disabled until the tray is available");
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// WebView2 startup
// ---------------------------------------------------------------------------

fn browser_arguments(debug: bool) -> String {
    // Note: do NOT disable msWebOOUI. It backs WebView2's permission prompts
    // and the built-in screen-share picker.
    let mut args = String::from(
        "--autoplay-policy=no-user-gesture-required \
         --disable-background-timer-throttling \
         --disable-backgrounding-occluded-windows \
         --disable-renderer-backgrounding \
         --disable-features=CalculateNativeWinOcclusion \
         --disable-component-update \
         --disable-domain-reliability \
         --disable-background-networking \
         --disable-sync \
         --no-first-run \
         --no-default-browser-check \
         --disable-default-apps \
         --disable-breakpad \
         --disable-client-side-phishing-detection",
    );
    if debug {
        args.push_str(" --remote-debugging-port=9222 --remote-allow-origins=*");
    }
    args
}

pub fn start_browser() {
    let a = app();
    let args = browser_arguments(a.args.debug);
    util::log(format!("webview2 args: {args}"));

    let options = CoreWebView2EnvironmentOptions::default();
    unsafe {
        options.set_additional_browser_arguments(args);
    }
    let options: ICoreWebView2EnvironmentOptions = options.into();

    let user_data = a.args.user_data_dir.clone();
    if let Err(e) = std::fs::create_dir_all(&user_data) {
        util::log(format!("webview2: cannot create user data folder {}: {e}", user_data.display()));
    }
    util::log(format!("webview2 user data folder: {}", user_data.display()));
    let user_data_w = wide(&user_data.to_string_lossy());

    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |err, env| {
        match err {
            Ok(()) => match env {
                Some(env) => on_environment_ready(env),
                None => on_env_failed("WebView2 returned no environment".to_string()),
            },
            Err(e) => on_env_failed(format!("{e:?}")),
        }
        Ok(())
    }));

    let result = unsafe {
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            PCWSTR::from_raw(user_data_w.as_ptr()),
            &options,
            &handler,
        )
    };
    if let Err(e) = result {
        on_env_failed(format!("{e}"));
    }
}

fn on_env_failed(detail: String) {
    util::log(format!("webview2: environment creation failed: {detail}"));
    let text = format!(
        "Rushcord could not start the Microsoft Edge WebView2 engine.\r\n\r\n\
         Rushcord needs the Microsoft Edge WebView2 Runtime, which ships with Windows 10/11 \
         and Microsoft Edge. If it is missing or damaged, install it from Microsoft.\r\n\r\n\
         Details: {detail}"
    );
    let open_download = util::message_box_ok_cancel("Rushcord - WebView2 Runtime required", &text);
    if open_download {
        util::open_external("https://developer.microsoft.com/microsoft-edge/webview2/");
    }
    request_quit(app());
}

fn on_environment_ready(env: ICoreWebView2Environment) {
    let a = app();
    let mut version_pw = PWSTR::null();
    let version = if unsafe { env.BrowserVersionString(&mut version_pw) }.is_ok() {
        take_pwstr(version_pw)
    } else {
        String::new()
    };
    util::log(format!("webview2 runtime version: {version:?}"));
    a.browser_version.replace(version);
    a.environment.replace(Some(env.clone()));

    let hwnd = a.hwnd();
    let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |err, controller| {
        match err {
            Ok(()) => match controller {
                Some(controller) => on_main_controller_ready(controller),
                None => on_env_failed("WebView2 returned no controller".to_string()),
            },
            Err(e) => on_env_failed(format!("CreateCoreWebView2Controller failed: {e:?}")),
        }
        Ok(())
    }));
    if let Err(e) = unsafe { env.CreateCoreWebView2Controller(hwnd, &handler) } {
        on_env_failed(format!("CreateCoreWebView2Controller failed: {e}"));
    }
}

fn make_user_agent(version: &str) -> String {
    let version = version.trim();
    let major: String = version.chars().take_while(|c| c.is_ascii_digit()).collect();
    let major = if major.is_empty() { "130".to_string() } else { major };
    let platform = if cfg!(target_arch = "aarch64") {
        "Windows NT 10.0; ARM64"
    } else if cfg!(target_pointer_width = "64") {
        "Windows NT 10.0; Win64; x64"
    } else {
        "Windows NT 10.0"
    };
    let full = if version.is_empty() { "130.0.0.0" } else { version };
    format!(
        "Mozilla/5.0 ({platform}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36 Edg/{full}"
    )
}

fn configure_controller(controller: &ICoreWebView2Controller, hwnd: HWND) {
    unsafe {
        let mut rc = RECT::default();
        if GetClientRect(hwnd, &mut rc).is_ok() {
            let _ = controller.SetBounds(RECT { left: 0, top: 0, right: rc.right - rc.left, bottom: rc.bottom - rc.top });
        }
        let _ = controller.SetIsVisible(true);
        if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
            let _ = c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: 0x1e, G: 0x1f, B: 0x22 });
        }
        if let Ok(c3) = controller.cast::<ICoreWebView2Controller3>() {
            let _ = c3.SetShouldDetectMonitorScaleChanges(true);
        }
        if let Ok(c4) = controller.cast::<ICoreWebView2Controller4>() {
            let _ = c4.SetAllowExternalDrop(true);
        }
    }
}

fn configure_webview(webview: &ICoreWebView2, log_user_agent: bool) {
    let settings = match unsafe { webview.Settings() } {
        Ok(s) => s,
        Err(e) => {
            util::log(format!("webview2: Settings() failed: {e}"));
            return;
        }
    };
    unsafe {
        let _ = settings.SetIsScriptEnabled(true);
        let _ = settings.SetIsWebMessageEnabled(true);
        let _ = settings.SetAreDefaultScriptDialogsEnabled(true);
        let _ = settings.SetAreDevToolsEnabled(true);
        let _ = settings.SetAreDefaultContextMenusEnabled(true);
        let _ = settings.SetIsStatusBarEnabled(false);
        let _ = settings.SetIsZoomControlEnabled(true);
        let _ = settings.SetIsBuiltInErrorPageEnabled(true);
        let _ = settings.SetAreHostObjectsAllowed(false);
        if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
            let _ = s3.SetAreBrowserAcceleratorKeysEnabled(true);
        }
        if let Ok(s4) = settings.cast::<ICoreWebView2Settings4>() {
            let _ = s4.SetIsPasswordAutosaveEnabled(true);
            let _ = s4.SetIsGeneralAutofillEnabled(false);
        }
        if let Ok(s5) = settings.cast::<ICoreWebView2Settings5>() {
            let _ = s5.SetIsPinchZoomEnabled(true);
        }
        if let Ok(s6) = settings.cast::<ICoreWebView2Settings6>() {
            let _ = s6.SetIsSwipeNavigationEnabled(false);
        }
    }

    let ua = make_user_agent(&app().browser_version());
    if let Ok(s2) = settings.cast::<ICoreWebView2Settings2>() {
        let uaw = wide(&ua);
        unsafe {
            if let Err(e) = s2.SetUserAgent(PCWSTR::from_raw(uaw.as_ptr())) {
                util::log(format!("webview2: SetUserAgent failed: {e}"));
            }
        }
    }
    if log_user_agent {
        util::log(format!("webview2 user agent: {ua}"));
    }
}

fn on_main_controller_ready(controller: ICoreWebView2Controller) {
    let a = app();
    let webview = match unsafe { controller.CoreWebView2() } {
        Ok(w) => w,
        Err(e) => {
            on_env_failed(format!("CoreWebView2 failed: {e}"));
            return;
        }
    };
    a.controller.replace(Some(controller.clone()));
    a.webview.replace(Some(webview.clone()));

    configure_controller(&controller, a.hwnd());
    configure_webview(&webview, true);
    attach_controller_handlers(&controller);
    attach_webview_handlers(&webview, false, a.hwnd());
    if a.hidden_to_tray.get() {
        // Started via --autostart: the native window is hidden, so keep the
        // WebView hidden as well until the tray icon or a second launch shows it.
        let _ = unsafe { controller.SetIsVisible(false) };
    }

    let url_w = wide(&a.args.initial_url);
    if let Err(e) = unsafe { webview.Navigate(PCWSTR::from_raw(url_w.as_ptr())) } {
        util::log(format!("webview2: Navigate failed: {e}"));
    }
    util::log(format!("main webview ready; navigating to {}", a.args.initial_url));

    update_main_bounds(a);
    update_memory_level(a);
}

// ---------------------------------------------------------------------------
// WebView2 event handlers
// ---------------------------------------------------------------------------

fn attach_controller_handlers(controller: &ICoreWebView2Controller) {
    let mut token = 0i64;
    let handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_sender, args| {
        on_accelerator_key(args);
        Ok(())
    }));
    if let Err(e) = unsafe { controller.add_AcceleratorKeyPressed(&handler, &mut token) } {
        util::log(format!("webview2: add_AcceleratorKeyPressed failed: {e}"));
    }
}

fn attach_webview_handlers(webview: &ICoreWebView2, is_popup: bool, hwnd: HWND) {
    unsafe {
        let mut token = 0i64;

        let handler = NavigationStartingEventHandler::create(Box::new(move |_sender, args| {
            on_navigation_starting(args, is_popup);
            Ok(())
        }));
        if let Err(e) = webview.add_NavigationStarting(&handler, &mut token) {
            util::log(format!("webview2: add_NavigationStarting failed: {e}"));
        }

        let handler = NavigationCompletedEventHandler::create(Box::new(move |_sender, args| {
            on_navigation_completed(args, is_popup);
            Ok(())
        }));
        if let Err(e) = webview.add_NavigationCompleted(&handler, &mut token) {
            util::log(format!("webview2: add_NavigationCompleted failed: {e}"));
        }

        let handler = DocumentTitleChangedEventHandler::create(Box::new(move |sender, _args| {
            on_document_title_changed(sender, hwnd);
            Ok(())
        }));
        if let Err(e) = webview.add_DocumentTitleChanged(&handler, &mut token) {
            util::log(format!("webview2: add_DocumentTitleChanged failed: {e}"));
        }

        let handler = NewWindowRequestedEventHandler::create(Box::new(move |_sender, args| {
            if let Some(args) = args {
                handle_new_window_requested(args, hwnd);
            }
            Ok(())
        }));
        if let Err(e) = webview.add_NewWindowRequested(&handler, &mut token) {
            util::log(format!("webview2: add_NewWindowRequested failed: {e}"));
        }

        let handler = PermissionRequestedEventHandler::create(Box::new(move |_sender, args| {
            on_permission_requested(args);
            Ok(())
        }));
        if let Err(e) = webview.add_PermissionRequested(&handler, &mut token) {
            util::log(format!("webview2: add_PermissionRequested failed: {e}"));
        }

        let handler = WindowCloseRequestedEventHandler::create(Box::new(move |_sender, _args| {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            Ok(())
        }));
        if let Err(e) = webview.add_WindowCloseRequested(&handler, &mut token) {
            util::log(format!("webview2: add_WindowCloseRequested failed: {e}"));
        }

        let handler = ProcessFailedEventHandler::create(Box::new(move |_sender, args| {
            on_process_failed(args, is_popup, hwnd);
            Ok(())
        }));
        if let Err(e) = webview.add_ProcessFailed(&handler, &mut token) {
            util::log(format!("webview2: add_ProcessFailed failed: {e}"));
        }

        if !is_popup {
            match webview.cast::<ICoreWebView2_24>() {
                Ok(wv24) => {
                    let handler = NotificationReceivedEventHandler::create(Box::new(move |_sender, args| {
                        on_notification_received(args);
                        Ok(())
                    }));
                    if let Err(e) = wv24.add_NotificationReceived(&handler, &mut token) {
                        util::log(format!("webview2: add_NotificationReceived failed: {e}"));
                    }
                }
                Err(e) => util::log(format!("webview2: notifications API unavailable: {e}")),
            }

            match webview.cast::<ICoreWebView2_27>() {
                Ok(wv27) => {
                    let handler = ScreenCaptureStartingEventHandler::create(Box::new(move |_sender, args| {
                        if let Some(args) = args {
                            let mut handled_b = BOOL(0);
                            let mut cancel_b = BOOL(0);
                            let _ = args.Handled(&mut handled_b);
                            let _ = args.Cancel(&mut cancel_b);
                            let handled = handled_b.as_bool();
                            let cancel = cancel_b.as_bool();
                            util::log(format!(
                                "ScreenCaptureStarting: leaving default picker intact (handled={handled}, cancel={cancel})"
                            ));
                        }
                        Ok(())
                    }));
                    if let Err(e) = wv27.add_ScreenCaptureStarting(&handler, &mut token) {
                        util::log(format!("webview2: add_ScreenCaptureStarting failed: {e}"));
                    }
                }
                Err(e) => util::log(format!("webview2: screen capture API unavailable: {e}")),
            }
        }
    }
}

fn get_pwstr(mut f: impl FnMut(*mut PWSTR) -> windows::core::Result<()>) -> String {
    let mut p = PWSTR::null();
    if f(&mut p).is_ok() {
        take_pwstr(p)
    } else {
        String::new()
    }
}

fn on_navigation_starting(args: Option<ICoreWebView2NavigationStartingEventArgs>, is_popup: bool) {
    let Some(args) = args else { return };
    let uri = get_pwstr(|p| unsafe { args.Uri(p) });
    let allowed = if is_popup {
        util::is_popup_navigation_allowed(&uri)
    } else {
        util::is_main_navigation_allowed(&uri)
    };
    if allowed {
        util::log(format!("navigation ({}): {uri}", if is_popup { "popup" } else { "main" }));
    } else {
        let _ = unsafe { args.SetCancel(true) };
        util::log(format!(
            "navigation blocked ({}): {uri}",
            if is_popup { "popup" } else { "main" }
        ));
        util::open_external(&uri);
    }
}

fn on_navigation_completed(args: Option<ICoreWebView2NavigationCompletedEventArgs>, is_popup: bool) {
    let Some(args) = args else { return };
    let mut ok_b = BOOL(0);
    let _ = unsafe { args.IsSuccess(&mut ok_b) };
    if ok_b.as_bool() {
        util::log(format!("navigation completed ({})", if is_popup { "popup" } else { "main" }));
    } else {
        let mut status = COREWEBVIEW2_WEB_ERROR_STATUS(0);
        let _ = unsafe { args.WebErrorStatus(&mut status) };
        util::log(format!(
            "navigation failed ({}): WebErrorStatus={}",
            if is_popup { "popup" } else { "main" },
            status.0
        ));
    }
}

fn on_document_title_changed(sender: Option<ICoreWebView2>, hwnd: HWND) {
    let Some(sender) = sender else { return };
    let title = get_pwstr(|p| unsafe { sender.DocumentTitle(p) });
    let title = title.trim();
    let title = if title.is_empty() { util::APP_NAME } else { title };
    let w = wide(title);
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR::from_raw(w.as_ptr()));
    }
}

fn on_permission_requested(args: Option<ICoreWebView2PermissionRequestedEventArgs>) {
    let Some(args) = args else { return };
    let uri = get_pwstr(|p| unsafe { args.Uri(p) });
    let mut kind_v = COREWEBVIEW2_PERMISSION_KIND(0);
    let _ = unsafe { args.PermissionKind(&mut kind_v) };
    let kind = kind_v.0;
    let trusted = util::is_trusted_permission_origin(&uri);

    let allowed_kind = kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE.0
        || kind == COREWEBVIEW2_PERMISSION_KIND_CAMERA.0
        || kind == COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS.0
        || kind == COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ.0
        || kind == COREWEBVIEW2_PERMISSION_KIND_FILE_READ_WRITE.0
        || kind == COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY.0
        || kind == COREWEBVIEW2_PERMISSION_KIND_LOCAL_FONTS.0
        || kind == COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS.0;

    // Autoplay is harmless and useful for embedded media; everything else is
    // limited to Discord (or localhost in dev mode).
    let allow = (kind == COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY.0) || (trusted && allowed_kind);
    let state = if allow {
        COREWEBVIEW2_PERMISSION_STATE_ALLOW
    } else {
        COREWEBVIEW2_PERMISSION_STATE_DENY
    };
    match unsafe { args.SetState(state) } {
        Ok(()) => util::log(format!(
            "permission: kind={kind} trusted={trusted} origin={uri} -> {}",
            if allow { "allow" } else { "deny" }
        )),
        Err(e) => util::log(format!("permission: SetState failed: {e}")),
    }
}

fn on_accelerator_key(args: Option<ICoreWebView2AcceleratorKeyPressedEventArgs>) {
    let Some(args) = args else { return };
    let mut kind_v = COREWEBVIEW2_KEY_EVENT_KIND(0);
    let _ = unsafe { args.KeyEventKind(&mut kind_v) };
    let kind = kind_v.0;
    let is_down = kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN.0
        || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN.0;
    if !is_down {
        return;
    }
    let mut vk = 0u32;
    let _ = unsafe { args.VirtualKey(&mut vk) };
    let a = app();
    if vk == VK_F11.0 as u32 {
        toggle_fullscreen(a);
        let _ = unsafe { args.SetHandled(true) };
    } else if vk == VK_ESCAPE.0 as u32 && a.fullscreen.borrow().is_some() {
        toggle_fullscreen(a);
        let _ = unsafe { args.SetHandled(true) };
    }
}

fn on_process_failed(
    args: Option<ICoreWebView2ProcessFailedEventArgs>,
    is_popup: bool,
    hwnd: HWND,
) {
    let Some(args) = args else { return };
    let mut kind_v = COREWEBVIEW2_PROCESS_FAILED_KIND(0);
    let _ = unsafe { args.ProcessFailedKind(&mut kind_v) };
    let kind = kind_v.0;
    util::log(format!(
        "ProcessFailed ({}): kind={kind}",
        if is_popup { "popup" } else { "main" }
    ));
    let a = app();
    if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED.0 {
        let main = a.hwnd();
        if !main.0.is_null() {
            let _ = unsafe { PostMessageW(Some(main), util::WM_APP_BROWSER_EXITED, WPARAM(0), LPARAM(0)) };
        }
    } else if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED.0
        || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED.0
    {
        if is_popup {
            let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        } else {
            let _ = unsafe { PostMessageW(Some(hwnd), util::WM_APP_RELOAD, WPARAM(0), LPARAM(0)) };
        }
    }
}

fn on_browser_exited(a: &App) {
    if a.quitting.get() {
        return;
    }
    util::log("browser process exited unexpectedly; closing");
    let _ = a.quitting.replace(true);
    util::message_box_error(
        "Rushcord",
        "The WebView2 browser process exited unexpectedly.\r\n\r\nRushcord will close. Please start it again.",
    );
    let hwnd = a.hwnd();
    if !hwnd.0.is_null() {
        let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
}

// ---------------------------------------------------------------------------
// New window / popup handling
// ---------------------------------------------------------------------------

struct PopupFeatures {
    rect: RECT,
}

fn popup_features(args: &ICoreWebView2NewWindowRequestedEventArgs, opener: HWND) -> PopupFeatures {
    let a = app();
    unsafe {
        let hmon = MonitorFromWindow(opener, MONITOR_DEFAULTTONEAREST);
        let work = work_area_for_monitor(hmon);
        let scale = scale_for_dpi(GetDpiForWindow(opener));
        let work_w = (work.right - work.left).max(1);
        let work_h = (work.bottom - work.top).max(1);

        let mut w_spec: Option<u32> = None;
        let mut h_spec: Option<u32> = None;
        let mut left_spec: Option<u32> = None;
        let mut top_spec: Option<u32> = None;

        if let Ok(wf) = args.WindowFeatures() {
            let mut has_pos = BOOL(0);
            let mut has_size = BOOL(0);
            if wf.HasSize(&mut has_size).is_ok() && has_size.as_bool() {
                let (mut w, mut h) = (0u32, 0u32);
                if wf.Width(&mut w).is_ok() && wf.Height(&mut h).is_ok() && w > 0 && h > 0 {
                    w_spec = Some(w);
                    h_spec = Some(h);
                }
            }
            if wf.HasPosition(&mut has_pos).is_ok() && has_pos.as_bool() {
                let (mut l, mut t) = (0u32, 0u32);
                if wf.Left(&mut l).is_ok() && wf.Top(&mut t).is_ok() {
                    left_spec = Some(l);
                    top_spec = Some(t);
                }
            }
        }

        let min_w = (380.0 * scale).round() as i32;
        let min_h = (320.0 * scale).round() as i32;
        let w = (w_spec.map(|v| v as i32).unwrap_or((580.0 * scale).round() as i32))
            .clamp(min_w.min(work_w), work_w);
        let h = (h_spec.map(|v| v as i32).unwrap_or((760.0 * scale).round() as i32))
            .clamp(min_h.min(work_h), work_h);

        let mut op_rect = RECT::default();
        let _ = GetWindowRect(opener, &mut op_rect);
        let default_x = op_rect.left + ((op_rect.right - op_rect.left) - w) / 2;
        let default_y = op_rect.top + ((op_rect.bottom - op_rect.top) - h) / 2;

        let x = util::clamp_i32(
            left_spec.map(|v| v as i32).unwrap_or(default_x),
            work.left,
            work.right - w,
        );
        let y = util::clamp_i32(
            top_spec.map(|v| v as i32).unwrap_or(default_y),
            work.top,
            work.bottom - h,
        );
        let _ = a;
        PopupFeatures { rect: RECT { left: x, top: y, right: x + w, bottom: y + h } }
    }
}

fn handle_new_window_requested(args: ICoreWebView2NewWindowRequestedEventArgs, opener: HWND) {
    let uri = get_pwstr(|p| unsafe { args.Uri(p) });

    if !util::is_popup_target_allowed(&uri) {
        let _ = unsafe { args.SetHandled(true) };
        util::log(format!("new window -> external: {uri}"));
        util::open_external(&uri);
        return;
    }

    let features = popup_features(&args, opener);
    let _ = unsafe { args.SetHandled(true) };
    let deferral = match unsafe { args.GetDeferral() } {
        Ok(d) => d,
        Err(e) => {
            util::log(format!("new window: GetDeferral failed: {e}"));
            return;
        }
    };

    util::log(format!("new window -> popup: {uri}"));
    create_popup(uri, features, Some((args, deferral)), opener);
}

fn create_popup(
    _uri: String,
    features: PopupFeatures,
    pending: Option<(ICoreWebView2NewWindowRequestedEventArgs, ICoreWebView2Deferral)>,
    opener: HWND,
) {
    let a = app();
    let Some(env) = a.environment.borrow().clone() else {
        util::log("popup: no WebView2 environment");
        if let Some((_, deferral)) = pending {
            let _ = unsafe { deferral.Complete() };
        }
        return;
    };

    let hinstance = unsafe {
        GetModuleHandleW(None)
            .map(|h| HINSTANCE(h.0))
            .unwrap_or_default()
    };
    let r = features.rect;
    let hwnd = match unsafe {
        CreateWindowExW(
            windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
            w!("Rushcord.MainWindow"),
            w!("Rushcord"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            r.left,
            r.top,
            (r.right - r.left).max(200),
            (r.bottom - r.top).max(200),
            None,
            None,
            Some(hinstance),
            None,
        )
    } {
        Ok(h) => h,
        Err(e) => {
            util::log(format!("popup: CreateWindowExW failed: {e}"));
            if let Some((_, deferral)) = pending {
                let _ = unsafe { deferral.Complete() };
            }
            return;
        }
    };

    apply_dark_titlebar(hwnd);
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_BIG as usize)),
            Some(LPARAM(a.icon_big.get())),
        );
        windows::Win32::UI::WindowsAndMessaging::SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_SMALL as usize)),
            Some(LPARAM(a.icon_small.get())),
        );
    }

    let key = hwnd.0 as isize;
    a.popups.borrow_mut().insert(key, Popup { controller: None, webview: None });

    let pending_slot = Rc::new(RefCell::new(pending));
    let pending_cb = pending_slot.clone();
    let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |err, controller| {
        finish_popup_creation(key, pending_cb.borrow_mut().take(), err, controller, opener);
        Ok(())
    }));

    if let Err(e) = unsafe { env.CreateCoreWebView2Controller(hwnd, &handler) } {
        util::log(format!("popup: CreateCoreWebView2Controller failed: {e}"));
        fail_popup(key, pending_slot.borrow_mut().take());
    }
}

fn fail_popup(
    key: isize,
    pending: Option<(ICoreWebView2NewWindowRequestedEventArgs, ICoreWebView2Deferral)>,
) {
    let a = app();
    let entry = a.popups.borrow_mut().remove(&key);
    if let Some(p) = entry {
        if let Some(c) = p.controller {
            let _ = unsafe { c.Close() };
        }
    }
    let hwnd = HWND(key as *mut c_void);
    if !hwnd.0.is_null() {
        let _ = unsafe { DestroyWindow(hwnd) };
    }
    if let Some((_, deferral)) = pending {
        let _ = unsafe { deferral.Complete() };
    }
}

fn finish_popup_creation(
    key: isize,
    pending: Option<(ICoreWebView2NewWindowRequestedEventArgs, ICoreWebView2Deferral)>,
    err: windows::core::Result<()>,
    controller: Option<ICoreWebView2Controller>,
    _opener: HWND,
) {
    let a = app();
    let hwnd = HWND(key as *mut c_void);
    let controller = match (err, controller) {
        (Ok(()), Some(c)) => c,
        (Err(e), _) => {
            util::log(format!("popup: controller creation failed: {e:?}"));
            fail_popup(key, pending);
            return;
        }
        _ => {
            util::log("popup: controller creation returned no controller");
            fail_popup(key, pending);
            return;
        }
    };

    let webview = match unsafe { controller.CoreWebView2() } {
        Ok(w) => w,
        Err(e) => {
            util::log(format!("popup: CoreWebView2 failed: {e}"));
            let _ = unsafe { controller.Close() };
            fail_popup(key, pending);
            return;
        }
    };

    if !a.popups.borrow().contains_key(&key) {
        // The popup was closed while its controller was still being created.
        let _ = unsafe { controller.Close() };
        if let Some((_, deferral)) = pending {
            let _ = unsafe { deferral.Complete() };
        }
        return;
    }
    {
        let mut map = a.popups.borrow_mut();
        if let Some(p) = map.get_mut(&key) {
            p.controller = Some(controller.clone());
            p.webview = Some(webview.clone());
        }
    }

    configure_controller(&controller, hwnd);
    configure_webview(&webview, false);
    attach_webview_handlers(&webview, true, hwnd);

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
    }
    let _ = unsafe { controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };

    match pending {
        Some((args, deferral)) => match unsafe { args.SetNewWindow(&webview) } {
            Ok(()) => {
                // UserAgent changes only take effect at the next navigation. The
                // window.open navigation is already queued on this WebView, so
                // re-apply settings after it is attached as the new window target
                // and before completing the deferral lets the navigation start.
                configure_webview(&webview, true);
                let _ = unsafe { deferral.Complete() };
                util::log("popup: ready (deferral completed)");
            }
            Err(e) => {
                util::log(format!("popup: SetNewWindow failed: {e}"));
                let _ = unsafe { deferral.Complete() };
                close_popup(key);
            }
        },
        None => {
            // Not currently used (all popups are created from NewWindowRequested),
            // but keep a sensible fallback.
            let _ = webview;
        }
    }
}

fn close_popup(key: isize) {
    let a = app();
    let entry = a.popups.borrow_mut().remove(&key);
    if let Some(p) = entry {
        if let Some(c) = p.controller {
            let _ = unsafe { c.Close() };
        }
    }
    let hwnd = HWND(key as *mut c_void);
    if !hwnd.0.is_null() {
        let _ = unsafe { DestroyWindow(hwnd) };
    }
}

// ---------------------------------------------------------------------------
// Notifications
// ---------------------------------------------------------------------------

fn dismiss_active_notification(a: &App, report_closed: bool, clear_balloon: bool) {
    let active = a.active_notification.borrow_mut().take();
    let Some(active) = active else { return };
    if active.close_token != 0 {
        let _ = unsafe { active.notification.remove_CloseRequested(active.close_token) };
    }
    if report_closed {
        match unsafe { active.notification.ReportClosed() } {
            Ok(()) => util::log("notification: reported closed"),
            Err(e) => util::log(format!("notification: ReportClosed failed: {e}")),
        }
    }
    if clear_balloon {
        tray::clear_balloon(a.hwnd());
    }
}

fn on_notification_received(args: Option<ICoreWebView2NotificationReceivedEventArgs>) {
    let Some(args) = args else { return };
    let a = app();

    if !a.tray_added.get() {
        util::log("notification: no tray icon; leaving notification to WebView2");
        return;
    }

    let origin = get_pwstr(|p| unsafe { args.SenderOrigin(p) });
    if !util::is_trusted_permission_origin(&origin) {
        util::log(format!("notification: blocked untrusted origin {origin}"));
        let _ = unsafe { args.SetHandled(true) };
        return;
    }

    let notification = match unsafe { args.Notification() } {
        Ok(n) => n,
        Err(e) => {
            util::log(format!("notification: Notification() failed: {e}"));
            return;
        }
    };

    let title = get_pwstr(|p| unsafe { notification.Title(p) });
    let body = get_pwstr(|p| unsafe { notification.Body(p) });
    let mut silent_b = BOOL(0);
    let _ = unsafe { notification.IsSilent(&mut silent_b) };
    let silent = silent_b.as_bool();

    // A new balloon replaces the previous one.
    dismiss_active_notification(a, true, false);

    if !tray::show_balloon(a.hwnd(), a.icon_big(), &title, &body, silent) {
        util::log("notification: tray::show_balloon failed; leaving notification unhandled");
        return;
    }

    if let Err(e) = unsafe { args.SetHandled(true) } {
        util::log(format!("notification: SetHandled failed: {e}"));
        tray::clear_balloon(a.hwnd());
        return;
    }

    let id = a.notification_seq.get() + 1;
    a.notification_seq.set(id);

    let mut close_token = 0i64;
    let handler = NotificationCloseRequestedEventHandler::create(Box::new(move |_sender, _args| {
        on_notification_close_requested(id);
        Ok(())
    }));
    if let Err(e) = unsafe { notification.add_CloseRequested(&handler, &mut close_token) } {
        util::log(format!("notification: add_CloseRequested failed: {e}"));
        close_token = 0;
    }

    a.active_notification.replace(Some(ActiveNotification {
        id,
        notification: notification.clone(),
        close_token,
    }));

    match unsafe { notification.ReportShown() } {
        Ok(()) => util::log(format!(
            "notification shown: origin={origin} title={title:?} body={body:?} silent={silent}"
        )),
        Err(e) => util::log(format!("notification: ReportShown failed: {e}")),
    }
}

fn on_notification_close_requested(id: u64) {
    let a = app();
    let mut slot = a.active_notification.borrow_mut();
    let matches = slot.as_ref().is_some_and(|n| n.id == id);
    if matches {
        let _ = slot.take();
        drop(slot);
        // CloseRequested originates from web code (notification.close()), so
        // ReportClosed must not be called.
        tray::clear_balloon(a.hwnd());
        util::log("notification: closed by page");
    }
}

fn on_notification_clicked(a: &App) {
    show_main(a);
    let active = a.active_notification.borrow_mut().take();
    let Some(active) = active else { return };
    if active.close_token != 0 {
        let _ = unsafe { active.notification.remove_CloseRequested(active.close_token) };
    }
    let _ = unsafe { active.notification.ReportClicked() };
    let _ = unsafe { active.notification.ReportClosed() };
    util::log("notification: clicked");
}

fn on_notification_timeout(a: &App) {
    util::log("notification: balloon timed out or was dismissed");
    dismiss_active_notification(a, true, false);
}

// ---------------------------------------------------------------------------
// Main window state transitions
// ---------------------------------------------------------------------------

fn update_main_bounds(a: &App) {
    let Some(controller) = a.controller() else { return };
    let hwnd = a.hwnd();
    if hwnd.0.is_null() {
        return;
    }
    let mut rc = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut rc) }.is_ok() {
        let bounds = RECT { left: 0, top: 0, right: rc.right - rc.left, bottom: rc.bottom - rc.top };
        let _ = unsafe { controller.SetBounds(bounds) };
    }
}

fn update_popup_bounds(a: &App, key: isize) {
    let Some(controller) = a.popup_controller(key) else { return };
    let hwnd = HWND(key as *mut c_void);
    let mut rc = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut rc) }.is_ok() {
        let bounds = RECT { left: 0, top: 0, right: rc.right - rc.left, bottom: rc.bottom - rc.top };
        let _ = unsafe { controller.SetBounds(bounds) };
    }
}

fn focus_main_webview(a: &App) {
    if let Some(controller) = a.controller() {
        let _ = unsafe { controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
    }
}

fn focus_popup_webview(a: &App, key: isize) {
    if let Some(controller) = a.popup_controller(key) {
        let _ = unsafe { controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
    }
}

fn update_memory_level(a: &App) {
    let hwnd = a.hwnd();
    if hwnd.0.is_null() || a.destroyed.get() {
        return;
    }
    let low = a.hidden_to_tray.get()
        || unsafe { IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() };
    if a.memory_low.get() == low {
        return;
    }
    let Some(webview) = a.webview() else { return };
    let Ok(wv19) = webview.cast::<ICoreWebView2_19>() else {
        return;
    };
    let level = if low {
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
    } else {
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
    };
    match unsafe { wv19.SetMemoryUsageTargetLevel(level) } {
        Ok(()) => {
            a.memory_low.set(low);
            util::log(format!(
                "memory target level -> {}",
                if low { "LOW" } else { "NORMAL" }
            ));
        }
        Err(e) => util::log(format!("SetMemoryUsageTargetLevel failed: {e}")),
    }
}

fn save_placement_to_config(a: &App, hwnd: HWND) {
    if a.fullscreen.borrow().is_some() || hwnd.0.is_null() {
        return;
    }
    let mut placement: WINDOWPLACEMENT = unsafe { std::mem::zeroed() };
    placement.length = size_of::<WINDOWPLACEMENT>() as u32;
    if unsafe { GetWindowPlacement(hwnd, &mut placement) }.is_err() {
        return;
    }
    let maximized = placement.showCmd == SW_SHOWMAXIMIZED.0 as u32;
    let r = placement.rcNormalPosition;
    let w = r.right - r.left;
    let h = r.bottom - r.top;
    if w < 320 || h < 240 {
        return;
    }
    {
        let mut cfg = a.config.borrow_mut();
        cfg.window = Some(WindowBox { x: r.left, y: r.top, w, h, maximized });
    }
    a.config.borrow().save();
}

fn hide_to_tray(a: &App, hwnd: HWND) {
    save_placement_to_config(a, hwnd);
    a.hidden_to_tray.set(true);
    if let Some(controller) = a.controller() {
        let _ = unsafe { controller.SetIsVisible(false) };
    }
    let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
    update_memory_level(a);
    util::log("window hidden to tray");
}

fn show_main(a: &App) {
    let hwnd = a.hwnd();
    if hwnd.0.is_null() || a.destroyed.get() {
        return;
    }
    a.hidden_to_tray.set(false);
    let was_iconic = unsafe { IsIconic(hwnd).as_bool() };
    let was_visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    unsafe {
        if was_iconic {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else if !was_visible {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let _ = SetForegroundWindow(hwnd);
        let _ = BringWindowToTop(hwnd);
    }
    if let Some(controller) = a.controller() {
        let _ = unsafe { controller.SetIsVisible(true) };
    }
    update_main_bounds(a);
    update_memory_level(a);
    let _ = unsafe { SetFocus(Some(hwnd)) };
    focus_main_webview(a);
    util::log("main window shown");
}

fn request_quit(a: &App) {
    if a.quitting.replace(true) {
        return;
    }
    let hwnd = a.hwnd();
    util::log("quit requested");
    if !hwnd.0.is_null() {
        let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
}

fn handle_tray_command(a: &App, cmd: TrayCommand) {
    match cmd {
        TrayCommand::Open => show_main(a),
        TrayCommand::Reload => {
            if let Some(webview) = a.webview() {
                let _ = unsafe { webview.Reload() };
                util::log("reload requested from tray");
            }
        }
        TrayCommand::ToggleCloseToTray => {
            let new_value;
            {
                let mut cfg = a.config.borrow_mut();
                cfg.close_to_tray = !cfg.close_to_tray;
                new_value = cfg.close_to_tray;
            }
            a.config.borrow().save();
            util::log(format!("close_to_tray = {new_value}"));
        }
        TrayCommand::ToggleStartup => {
            let target = !util::is_startup_enabled();
            match util::set_startup_enabled(target) {
                Ok(()) => util::log(format!("start_with_windows = {target}")),
                Err(e) => {
                    util::log(format!("startup toggle failed: {e}"));
                    util::message_box_error(
                        "Rushcord",
                        &format!("Could not update the \"Start with Windows\" setting:\r\n{e}"),
                    );
                }
            }
        }
        TrayCommand::Quit => request_quit(a),
    }
}

fn show_tray_menu(a: &App) {
    let hwnd = a.hwnd();
    if hwnd.0.is_null() {
        return;
    }
    let close_to_tray = a.config.borrow().close_to_tray;
    let startup = util::is_startup_enabled();
    if let Some(cmd) = tray::show_menu(hwnd, close_to_tray, startup) {
        handle_tray_command(a, cmd);
    }
}

fn toggle_fullscreen(a: &App) {
    let hwnd = a.hwnd();
    if hwnd.0.is_null() {
        return;
    }
    let existing = a.fullscreen.borrow_mut().take();
    if let Some(fs) = existing {
        unsafe {
            SetWindowLongPtrW(hwnd, GWL_STYLE, fs.style);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, fs.ex_style);
            let _ = SetWindowPlacement(hwnd, &fs.placement);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER,
            );
            let _ = SetForegroundWindow(hwnd);
        }
        update_main_bounds(a);
        focus_main_webview(a);
        util::log("fullscreen: off");
    } else {
        save_placement_to_config(a, hwnd);
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let mut placement: WINDOWPLACEMENT = std::mem::zeroed();
            placement.length = size_of::<WINDOWPLACEMENT>() as u32;
            if GetWindowPlacement(hwnd, &mut placement).is_err() {
                return;
            }
            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mon = monitor_info(hmon).rcMonitor;
            let new_style = (style & !(WS_OVERLAPPEDWINDOW.0 as isize)) | WS_POPUP.0 as isize | WS_VISIBLE.0 as isize;
            SetWindowLongPtrW(hwnd, GWL_STYLE, new_style);
            let _ = SetWindowPos(
                hwnd,
                None,
                mon.left,
                mon.top,
                (mon.right - mon.left).max(1),
                (mon.bottom - mon.top).max(1),
                SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOOWNERZORDER,
            );
            a.fullscreen.replace(Some(FullscreenState { style, ex_style, placement }));
        }
        focus_main_webview(a);
        util::log("fullscreen: on");
    }
}

fn apply_dpi_change(hwnd: HWND, lparam: LPARAM) {
    if lparam.0 == 0 {
        return;
    }
    let suggested = unsafe { &*(lparam.0 as *const RECT) };
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            None,
            suggested.left,
            suggested.top,
            suggested.right - suggested.left,
            suggested.bottom - suggested.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
}

fn apply_minmax(hwnd: HWND, lparam: LPARAM, is_popup: bool) {
    if lparam.0 == 0 {
        return;
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let scale = scale_for_dpi(dpi);
    let (min_w, min_h) = if is_popup { (380.0, 300.0) } else { (480.0, 360.0) };
    let info = unsafe { &mut *(lparam.0 as *mut windows::Win32::UI::WindowsAndMessaging::MINMAXINFO) };
    info.ptMinTrackSize.x = (min_w * scale).round() as i32;
    info.ptMinTrackSize.y = (min_h * scale).round() as i32;
}

fn taskbar_created_message() -> u32 {
    use std::sync::OnceLock;
    static MSG_ID: OnceLock<u32> = OnceLock::new();
    *MSG_ID.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

fn readd_tray_icon(a: &App) {
    let hwnd = a.hwnd();
    if hwnd.0.is_null() || a.destroyed.get() {
        return;
    }
    dismiss_active_notification(a, true, false);
    let ok = tray::add(hwnd, a.icon_small());
    a.tray_added.set(ok);
    util::log(format!("tray: TaskbarCreated -> re-added={ok}"));
}

// ---------------------------------------------------------------------------
// Window procedure
// ---------------------------------------------------------------------------

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if app_exists() {
        if let Some(result) = handle_message(hwnd, msg, wparam, lparam) {
            return result;
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn handle_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    let a = app();
    let key = hwnd.0 as isize;

    if key != 0 && key == a.hwnd_raw() {
        return handle_main_message(a, hwnd, msg, wparam, lparam);
    }

    // Popup windows (including ones whose controller is still pending).
    let is_popup = a.popups.borrow().contains_key(&key);
    if is_popup {
        return handle_popup_message(a, hwnd, key, msg, wparam, lparam);
    }
    None
}

fn handle_main_message(
    a: &App,
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    let taskbar_msg = taskbar_created_message();
    if taskbar_msg != 0 && msg == taskbar_msg {
        readd_tray_icon(a);
        return Some(LRESULT(0));
    }

    match msg {
        util::WM_APP_TRAY => {
            handle_tray_callback(a, lparam.0 as u32);
            Some(LRESULT(0))
        }
        util::WM_APP_SHOW => {
            show_main(a);
            Some(LRESULT(0))
        }
        util::WM_APP_RELOAD => {
            if let Some(webview) = a.webview() {
                util::log("reloading after renderer failure");
                let _ = unsafe { webview.Reload() };
            }
            Some(LRESULT(0))
        }
        util::WM_APP_BROWSER_EXITED => {
            on_browser_exited(a);
            Some(LRESULT(0))
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as u32;
            if let Some(cmd) = TrayCommand::from_id(id) {
                handle_tray_command(a, cmd);
            }
            Some(LRESULT(0))
        }
        WM_CLOSE => {
            let close_to_tray = a.config.borrow().close_to_tray;
            if !a.quitting.get() && close_to_tray && a.tray_added.get() {
                hide_to_tray(a, hwnd);
            } else {
                let _ = a.quitting.replace(true);
                save_placement_to_config(a, hwnd);
                let _ = unsafe { DestroyWindow(hwnd) };
            }
            Some(LRESULT(0))
        }
        WM_DESTROY => {
            on_main_destroy(a, hwnd);
            Some(LRESULT(0))
        }
        WM_SIZE => {
            if (wparam.0 & 0xFFFF) as u32 == SIZE_MINIMIZED {
                update_memory_level(a);
            } else {
                update_main_bounds(a);
                update_memory_level(a);
            }
            Some(LRESULT(0))
        }
        WM_MOVE => {
            if let Some(controller) = a.controller() {
                let _ = unsafe { controller.NotifyParentWindowPositionChanged() };
            }
            Some(LRESULT(0))
        }
        WM_SETFOCUS => {
            focus_main_webview(a);
            Some(LRESULT(0))
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 != WA_INACTIVE {
                focus_main_webview(a);
            }
            Some(LRESULT(0))
        }
        WM_GETMINMAXINFO => {
            apply_minmax(hwnd, lparam, false);
            Some(LRESULT(0))
        }
        WM_DPICHANGED => {
            apply_dpi_change(hwnd, lparam);
            Some(LRESULT(0))
        }
        WM_EXITSIZEMOVE => {
            save_placement_to_config(a, hwnd);
            Some(LRESULT(0))
        }
        WM_QUERYENDSESSION => {
            save_placement_to_config(a, hwnd);
            Some(LRESULT(1))
        }
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                let _ = a.quitting.replace(true);
                save_placement_to_config(a, hwnd);
            }
            Some(LRESULT(0))
        }
        _ => None,
    }
}

fn handle_popup_message(
    a: &App,
    hwnd: HWND,
    key: isize,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    match msg {
        WM_SIZE => {
            if (wparam.0 & 0xFFFF) as u32 == SIZE_MINIMIZED {
                // nothing to do
            } else {
                update_popup_bounds(a, key);
            }
            Some(LRESULT(0))
        }
        WM_MOVE => {
            if let Some(controller) = a.popup_controller(key) {
                let _ = unsafe { controller.NotifyParentWindowPositionChanged() };
            }
            Some(LRESULT(0))
        }
        WM_SETFOCUS => {
            focus_popup_webview(a, key);
            Some(LRESULT(0))
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 != WA_INACTIVE {
                focus_popup_webview(a, key);
            }
            Some(LRESULT(0))
        }
        WM_GETMINMAXINFO => {
            apply_minmax(hwnd, lparam, true);
            Some(LRESULT(0))
        }
        WM_DPICHANGED => {
            apply_dpi_change(hwnd, lparam);
            Some(LRESULT(0))
        }
        WM_CLOSE => {
            close_popup(key);
            Some(LRESULT(0))
        }
        WM_DESTROY => {
            let entry = a.popups.borrow_mut().remove(&key);
            if let Some(p) = entry {
                if let Some(c) = p.controller {
                    let _ = unsafe { c.Close() };
                }
            }
            Some(LRESULT(0))
        }
        _ => None,
    }
}

fn handle_tray_callback(a: &App, event: u32) {
    match event {
        WM_LBUTTONUP | WM_LBUTTONDBLCLK | 1024 /* NIN_SELECT */ => show_main(a),
        WM_RBUTTONUP | WM_CONTEXTMENU => show_tray_menu(a),
        1029 /* NIN_BALLOONUSERCLICK */ => on_notification_clicked(a),
        1028 /* NIN_BALLOONTIMEOUT */ => on_notification_timeout(a),
        1026 /* NIN_BALLOONSHOW */ => util::log("tray: balloon shown"),
        1027 /* NIN_BALLOONHIDE */ => {
            // Hide is also emitted when a balloon is replaced; timeout/click
            // are handled explicitly via their own notifications.
            util::log("tray: balloon hidden");
        }
        _ => {}
    }
}

fn on_main_destroy(a: &App, hwnd: HWND) {
    if a.destroyed.replace(true) {
        return;
    }
    util::log("main window destroyed; cleaning up");

    // Persist placement while the window is still valid.
    save_placement_to_config(a, hwnd);

    // Let Discord know that any visible notification is going away, then drop
    // the tray icon.
    dismiss_active_notification(a, true, false);
    if a.tray_added.replace(false) {
        tray::remove(hwnd);
    }

    // Close popups first.
    let keys: Vec<isize> = a.popups.borrow().keys().copied().collect();
    for key in keys {
        close_popup(key);
    }

    // Shut the main WebView2 controller down explicitly so its browser
    // processes exit promptly.
    let _ = a.webview.borrow_mut().take();
    let controller = a.controller.borrow_mut().take();
    if let Some(c) = controller {
        let _ = unsafe { c.Close() };
    }
    let _ = a.environment.borrow_mut().take();

    unsafe {
        PostQuitMessage(0);
    }
}

// ---------------------------------------------------------------------------
// Message loop and final cleanup
// ---------------------------------------------------------------------------

pub fn run_message_loop() {
    let mut msg = MSG::default();
    loop {
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    util::log("message loop exited");
}

/// Idempotent cleanup called after the message loop ends.
pub fn finalize() {
    if !app_exists() {
        return;
    }
    let a = app();
    dismiss_active_notification(a, true, false);
    if a.tray_added.replace(false) {
        let hwnd = a.hwnd();
        if !hwnd.0.is_null() {
            tray::remove(hwnd);
        }
    }
}
