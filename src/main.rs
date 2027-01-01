#![windows_subsystem = "windows"]

mod app;
mod config;
mod tray;
mod util;

use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

fn main() {
    std::panic::set_hook(Box::new(|info| {
        util::log(format!("PANIC: {info}"));
    }));

    let args = util::Args::parse();
    util::init_log(&args.log_path);
    util::log(format!(
        "Rushcord {} starting (pid {}, debug={}, dev={}, autostart={})",
        env!("CARGO_PKG_VERSION"),
        std::process::id(),
        args.debug,
        args.dev_mode,
        args.autostart
    ));
    util::log(format!(
        "initial_url={} log={} config={} profile={}",
        args.initial_url,
        args.log_path.display(),
        args.config_path.display(),
        args.user_data_dir.display()
    ));
    util::set_dev_mode(args.dev_mode);
    util::set_no_external(args.no_external);

    // Only one Rushcord may use the WebView2 profile at a time. Launching a
    // second copy brings the existing window to the front instead.
    let _instance_mutex = match util::acquire_single_instance() {
        Some(handle) => handle,
        None => {
            util::log("another instance is already running; asking it to show its window");
            if !util::signal_existing_instance() {
                util::log("single-instance: could not find the existing window");
            }
            return;
        }
    };

    util::refresh_startup_entry();

    unsafe {
        if let Err(e) = CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() {
            util::log(format!("CoInitializeEx failed (continuing): {e}"));
        }
    }

    app::init(args);

    if let Err(e) = app::create_main_window() {
        util::log(format!("fatal: {e}"));
        util::message_box_error("Rushcord", &format!("Rushcord could not create its window.\r\n\r\n{e}"));
        return;
    }

    app::start_browser();
    app::run_message_loop();
    app::finalize();

    unsafe {
        CoUninitialize();
    }
    util::log("Rushcord exited");
}
