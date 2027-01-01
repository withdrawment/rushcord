# Rushcord

A fast, tiny native Windows shell for Discord, written in Rust.

Rushcord hosts Discord's web client in the Microsoft Edge WebView2 engine using plain Win32 + COM. It does not bundle a browser engine or a UI framework: the whole application is a single **422 KB** statically linked `rushcord.exe` with no DLLs, no installer and no Visual C++ redistributable.

- **Ready-to-run binary:** [`dist/rushcord.exe`](dist/rushcord.exe) (release build, 432,128 bytes)
  - SHA-256: `8EBEE1CF0D0F147DB43B0EA4472966751D1EF350CEE9F02BA37F5D2710AB066E`
- **Requires:** 64-bit Windows 10 or 11 with the Microsoft Edge WebView2 Runtime (included with Windows 11 and current Windows 10; Rushcord offers to open the download page if it is missing).

---

## Features

- **Native window, native feel** – dark DWM title bar/border (Windows 11), custom multi-resolution icon, per-monitor-V2 DPI awareness, remembered position/size/maximized state clamped to a visible monitor.
- **Real Edge user agent** – built at runtime from the installed WebView2 version (`Chrome/<major>… Edg/<version>`), so Discord treats Rushcord as Edge instead of showing the default `WebView2` UA. The same UA is applied to popups.
- **Login stays logged in** – Discord runs in its own WebView2 profile under `%LOCALAPPDATA%\Rushcord\WebView2`.
- **Voice, video and screen share**
  - WebView2's built-in screen-share picker is left intact on purpose (the `msWebOOUI` feature is **not** disabled; disabling it is a well-known cause of picker deadlocks in other wrappers). `ScreenCaptureStarting` is only logged, never cancelled.
  - Trusted Discord origins are automatically granted microphone, camera, notifications, clipboard read, file read/write, autoplay, local fonts and multiple-downloads permissions. Other origins are denied.
- **Popups as real windows** – OAuth/`window.open`/`target=_blank` popups targeting Discord, about:blank or a list of identity providers open in native popup windows with the same dark chrome and memory profile; unknown external targets open in the default browser. Nested popups work.
- **Tray integration** – tray icon, close-to-tray (on by default), tray balloon notifications for `new Notification(...)` (click restores the window and reports the click back to the page), “Reload Discord”, “Start with Windows” and “Quit”.
- **Start with Windows** – writes `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Rushcord` = `"<exe>" --autostart`; refreshes the path on launch if the exe was moved. Autostart launches quietly into the tray.
- **Single instance** – launching Rushcord again restores and focuses the running window (even from the tray or from another popup).
- **Fullscreen** – `F11` toggles borderless fullscreen on the current monitor; `Esc` exits. Works from both normal and maximized states and restores the exact previous placement.
- **Memory aware** – when hidden to tray or minimized, the main WebView is switched to WebView2's `LOW` memory usage target (the renderer working set is trimmed to a few MB) and restored to `NORMAL` when shown.
- **Resilient** – a crashed renderer reloads the page automatically; popups whose renderer crashes are closed; an exited browser process shows a clear message and shuts down cleanly.
- **Logging** – timestamped log file for troubleshooting (`--debug` for a separate log plus remote debugging).

---

## Usage

1. Run `dist\rushcord.exe`.
2. Log in to Discord. The session is remembered.
3. Close the window to keep Rushcord running in the tray (toggle under the tray menu if you prefer closing to quit).
4. Right-click the tray icon for:
   - **Open Rushcord**
   - **Reload Discord**
   - **Close to Tray** (checked = closing hides to tray)
   - **Start with Windows** (checked = launches hidden in the tray at logon)
   - **Quit Rushcord**

Keyboard: `F11` fullscreen, `Esc` leave fullscreen (while fullscreen). Standard WebView2/Edge shortcuts (page zoom, find in page, reload, DevTools with `F12`) are enabled.

### Command-line options

| Option | Description |
| --- | --- |
| `--debug` | Use `rushcord-debug.log` and open a Chrome DevTools Protocol endpoint on `127.0.0.1:9222` (`--remote-allow-origins=*`). Intended for development/automation only: while active, any local process can control the page. |
| `--no-external` | Do not launch external URLs; only log what would be opened (useful for testing). |
| `--url=<url>` or `--url <url>` | Initial page. Only `https` Discord hosts and `http(s)` localhost pages are accepted; anything else falls back to `https://discord.com/app`. A localhost URL enables **dev mode** (localhost stays in-app and is treated as a trusted origin). |
| `--autostart` | Start hidden in the tray. This is what the “Start with Windows” entry passes. |
| `--log=<path>` | Override the log file path. |
| `--config=<path>` | Override the config file path. |
| `--user-data-dir=<dir>`, `--profile-dir=<dir>` | Override the WebView2 profile folder. |

### Files and registry

| What | Where |
| --- | --- |
| Config (INI) | `%APPDATA%\Rushcord\config.ini` — keys `window_x`, `window_y`, `window_w`, `window_h`, `maximized`, `close_to_tray` |
| Log | `%LOCALAPPDATA%\Rushcord\rushcord.log` (`rushcord-debug.log` with `--debug`) |
| WebView2 profile | `%LOCALAPPDATA%\Rushcord\WebView2` |
| Autostart | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `Rushcord` |

The log records navigation activity, permission decisions, notification titles/bodies, memory-level changes and process failures. It stays on the local machine.

---

## Building from source

Prerequisites: a stable Rust toolchain with the MSVC target (`x86_64-pc-windows-msvc`) and the Visual Studio C++ build tools (linker). No WebView2 SDK download is needed; everything comes from crates.

```powershell
cargo build --release
# -> target\release\rushcord.exe  (~422 KB, single static executable)
```

How the single-file build is achieved:

- `.cargo/config.toml` sets `-C target-feature=+crt-static`, so the C runtime is linked statically (no `VCRUNTIME140.dll` / `MSVCP140.dll`).
- `webview2-com-sys` links `WebView2LoaderStatic.lib`, so no `WebView2Loader.dll` is required.
- `Cargo.toml` release profile: `opt-level = "z"`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = true`.
- `build.rs` embeds the icon, version info and the application manifest (PerMonitorV2 DPI awareness, Windows 10/11 compatibility, UTF-8 active code page, long path aware, `asInvoker`).

`dumpbin /dependents dist\rushcord.exe` shows only OS libraries: `kernel32`, `user32`, `shell32`, `ole32`, `oleaut32`, `gdi32`, `combase`, `dwmapi`, `advapi32`, `ntdll`, `bcryptprimitives` and the `api-ms-win-core-synch` contract.

### Project layout

```
.cargo/config.toml     static CRT rustflags
Cargo.toml             dependencies, features, size-optimised release profile
build.rs               icon, version resource, application manifest
assets/icon.ico|png    generated app icon
tools/make_icon.py     Pillow script that generated the icon
src/main.rs            entry point: arguments, logging, single instance, COM, message loop
src/app.rs             application core: main window, WebView2 hosting, popups, permissions,
                       notifications, tray callbacks, fullscreen, memory level, cleanup
src/tray.rs            tray icon, native balloon notifications, popup menu
src/config.rs          INI config load/save
src/util.rs            argument parsing, URL policy, logging, shell/registry/single-instance helpers
dist/rushcord.exe      compiled release executable
```

---

## Architecture notes

- **Why not Tauri/wry?** Frameworks like wry/Tauri disable WebView2's `msWebOOUI` feature, which breaks the screen-share picker on Edge WebView2 (the picker never completes and `getDisplayMedia` hangs). Rushcord talks to WebView2 directly through `webview2-com`, leaves the picker enabled and does not touch that feature flag.
- **Browser arguments:** `--autoplay-policy=no-user-gesture-required`, background throttling disabled (`--disable-background-timer-throttling`, `--disable-backgrounding-occluded-windows`, `--disable-renderer-backgrounding`, `--disable-features=CalculateNativeWinOcclusion`), component updates/domain reliability/background networking/sync disabled, and assorted first-run/telemetry-style noise turned off. `--remote-debugging-port=9222 --remote-allow-origins=*` is added only with `--debug`.
- **Threading model:** single UI thread, apartment-threaded COM; app state is a leaked `&'static App` with `Cell`/`RefCell` fields and short borrows so re-entrant Win32/COM callbacks are safe.
- **Popup creation:** `NewWindowRequested` takes a deferral, creates a hidden native window, creates a WebView2 controller in the same environment, configures it, attaches handlers, attaches it with `SetNewWindow`, re-applies settings (UserAgent only takes effect on the next navigation), then completes the deferral. Windows are left unowned and centered/clamped to the opener's monitor work area.
- **Navigation policy:** main frame stays in-app for `about:blank`, `chrome-error://`, Discord domains, and localhost in dev mode; anything else is cancelled and handed to `ShellExecuteW` (`http`, `https`, `mailto`, `tel` only). Popups additionally allow the identity-provider allowlist in `src/util.rs`. The same allowlist is required to stay inside a popup; a popup navigating to an outside site is cancelled and sent to the default browser.
- **Notifications:** in-page `new Notification(...)` is intercepted via `NotificationReceived`, displayed as a tray balloon with the app icon, and reported back with `ReportShown` / `ReportClicked` / `ReportClosed`. Replacing, page-initiated `close()` (`CloseRequested`), timeout and click are all handled. Notifications from untrusted origins are suppressed.
- **Service-worker notifications:** WebView2's host API currently only exposes non-persistent notifications (`new Notification()`). Notifications raised with `ServiceWorkerRegistration.showNotification()` are not interceptable; WebView2 displays them itself as standard Windows toasts.

---

## Verification

Tested on Windows 11 (1920×1080) with WebView2 Runtime **159.0.4402.78** using the release executable and an isolated test profile. Local test pages were driven over CDP (`--debug`).

| Area | Result |
| --- | --- |
| Launch and startup | Main window appears; local page finished loading ~0.25 s after process start; `https://discord.com/app` reached `https://discord.com/login` and completed in ~2.0–2.3 s (warm runtime). |
| Real Discord login page | Loaded in the release build: title `Discord`, login form with email/password, Log In, Register, passkey and QR-code login all rendered; QR session reported ready. Screenshot verified. |
| User agent | `Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36 Edg/159.0.4402.78` in both main window and popups; `navigator.webdriver === false`. |
| Popups | Same-origin popup, `about:blank` popup written via `document.write`, popup opened from a popup, `window.opener`, `window.close()`; popup closed cleanly and disappeared from targets. |
| Link policy | Main-frame navigation to `https://example.com` blocked and passed to external opener (logged only with `--no-external`); `window.open('https://example.org/…')` from main and from popups likewise; external navigation inside a popup blocked and passed out. |
| Screen share | `getDisplayMedia({video:true})` raised `ScreenCaptureStarting` with `handled=false, cancel=false`; WebView2's native “Choose what to share” picker appeared with Window / Entire Screen tabs, sources and Share/Cancel; selecting Entire Screen produced a live screen video track (`video:screen:0:0`). Screenshots verified. |
| Camera permission | `getUserMedia({video:true})` produced `PermissionRequested kind=2` for the trusted localhost dev origin → allowed. (The test VM has no usable camera, so the stream then failed with `NotReadableError`, as expected.) |
| Notification permission | `Notification.requestPermission()` produced `PermissionRequested kind=4` → allowed → `granted`. |
| In-page notifications | `new Notification(...)` raised `NotificationReceived`; native balloon shown with app icon and title/body; timeout reported `ReportClosed`; simulated balloon click restored the window and reported click + closed; `notification.close()` from the page raised `CloseRequested` and cleared the balloon without reporting closed. Works while the window is hidden in the tray. |
| Service-worker notification | `registration.showNotification(...)` is displayed by WebView2's own Windows toast UI (not the tray balloon). |
| Fullscreen | `F11` (real keyboard input) → borderless 1920×1080 on the monitor; `Esc` → exact previous rect restored. Also verified from the maximized state (restores maximized). |
| Close to tray / memory level | `WM_CLOSE` hides window and WebView, logs `memory target level -> LOW`; minimizing does the same; restoring returns to `NORMAL`. |
| Tray commands | Open/restore via second-instance `WM_APP_SHOW`; Reload re-navigates; Close-to-Tray toggles and persists `close_to_tray=0`; Start with Windows writes/removes the Run value (`"<exe>" --autostart`); Quit exits cleanly and saves placement. |
| Autostart | `--autostart` starts with a hidden window, WebView hidden, memory level `LOW`; notification still arrives while hidden; launching a second instance shows the window and restores `NORMAL`. |
| Single instance | Second launch exits immediately (code 0) after signaling the running instance; window shown and foregrounded. |
| Config persistence | `config.ini` written atomically with window rect and flags; restart reuses saved placement. |
| Crash handling | Killing the renderer → `ProcessFailed kind=1` → automatic reload (navigation completed). Killing the browser process → native error dialog → after OK, clean shutdown with exit log. No orphaned WebView2 processes remained. |
| Binary | PE imports are OS DLLs only; no `VCRUNTIME140`/`MSVCP140`/`WebView2Loader.dll`; embedded manifest contains PerMonitorV2, `asInvoker`, `longPathAware`, `activeCodePage=UTF-8`, supportedOS list. Without `--debug`, port 9222 is closed. |

### Memory measurements (release build)

Measured with `WorkingSet` (WS) and `PrivateMemorySize` of `rushcord.exe` plus every `msedgewebview2.exe` process whose command line belongs to Rushcord's profile.

| Scenario | `rushcord.exe` | All processes (WS) | All processes (private) |
| --- | --- | --- | --- |
| Simple local page, visible | 18.1 MB WS / 2.8 MB private | 298 MB | 140 MB |
| Simple local page, hidden to tray | 18.1 MB WS / 2.8 MB private | 249 MB | 140 MB |
| Discord login page, visible | 18.2 MB WS / 2.8 MB private | 570–648 MB | 398–481 MB |
| Discord login page, hidden to tray | 18.2 MB WS / 2.8 MB private | ~332 MB | ~385–481 MB |

WebView2 low-memory mode trims the renderer's working set (e.g. 323 MB → 6.4 MB when Discord is hidden), but Chromium keeps its private commit and browser/GPU/utility processes allocated.

**Honest assessment:** the Rushcord executable itself is tiny (~18 MB working set, ~3 MB private) and starts almost instantly, but the RAM footprint you will see in Task Manager is dominated by Microsoft's WebView2/Chromium engine plus Discord's own web app. Realistic use is several hundred MB while the window is open (more in a logged-in session heavy on images/voice), dropping to roughly 330–350 MB working set while hidden in the tray. No wrapper around Discord's web client can honestly run it in tens of megabytes; if you need that, a from-scratch native client speaking Discord's API/gateway would be a different project.

---

## Known limitations and untested areas

- **Not logged into a real Discord account during automated testing.** The real `discord.com/login` page was loaded and rendered in the release build, and the building blocks Discord needs were verified individually (user agent, popups, camera permission handling, screen-share picker + real capture stream, notifications, renderer crash reload, session persistence). Actual voice/video calls inside a logged-in account, real incoming message notifications, server switching, etc. rely on WebView2's standard Chromium behaviour and were not exercised end-to-end here.
- **No microphone or working camera on the test machine.** Camera permission was requested and granted, then the stream failed because the device could not start (`NotReadableError`); microphone requests returned `NotFoundError` because no audio input device exists on the VM. Microphone uses the same trusted-origin permission branch as camera and notifications.
- **Service-worker notifications** use WebView2's built-in Windows toast rather than Rushcord's tray balloon (WebView2 does not expose persistent notifications to hosts yet).
- **OAuth popup allowlist:** only the identity providers listed in `src/util.rs` stay inside popups; a provider not on the list opens in the default browser instead. Extend the list there if you need more.
- A popup that starts at `about:blank` in-app and later navigates to an outside site will have that navigation cancelled and opened externally, leaving the blank popup open (rare edge case).
- WebView2 Runtime updates are delivered by Microsoft Edge; Rushcord has no self-updater. Discord is a fast-moving web app, so an engine that old could eventually stop being supported by Discord.
- This is an unofficial third-party wrapper and is not affiliated with or endorsed by Discord Inc. Use at your own risk.

## Troubleshooting

- Check `%LOCALAPPDATA%\Rushcord\rushcord.log` (or run with `--debug` for `rushcord-debug.log` and DevTools/CDP on port 9222).
- “WebView2 Runtime required”: install the Evergreen WebView2 Runtime from Microsoft (`https://developer.microsoft.com/microsoft-edge/webview2/`).
- If Discord shows a blank page or weird behaviour after an update, try the tray menu's **Reload Discord**; the renderer-crash path also reloads automatically.
- Reset a corrupted profile by closing Rushcord and removing `%LOCALAPPDATA%\Rushcord\WebView2` (you will need to log in again).

## License

MIT.
