//! Persistent settings stored in a tiny INI-style file.

use std::{fs, path::PathBuf};

use crate::util;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowBox {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub maximized: bool,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub window: Option<WindowBox>,
    pub close_to_tray: bool,
    pub path: PathBuf,
}

impl Config {
    pub fn load(path: PathBuf) -> Self {
        let mut cfg = Config {
            window: None,
            close_to_tray: true,
            path,
        };

        let Ok(text) = fs::read_to_string(&cfg.path) else {
            return cfg;
        };

        let mut x: Option<i32> = None;
        let mut y: Option<i32> = None;
        let mut w: Option<i32> = None;
        let mut h: Option<i32> = None;
        let mut maximized = false;

        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') || line.starts_with('[') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim();
            match key.as_str() {
                "window_x" => x = value.parse().ok(),
                "window_y" => y = value.parse().ok(),
                "window_w" => w = value.parse().ok(),
                "window_h" => h = value.parse().ok(),
                "maximized" => maximized = parse_bool(value).unwrap_or(false),
                "close_to_tray" => {
                    if let Some(v) = parse_bool(value) {
                        cfg.close_to_tray = v;
                    }
                }
                _ => {}
            }
        }

        if let (Some(x), Some(y), Some(w), Some(h)) = (x, y, w, h) {
            if w > 0 && h > 0 {
                cfg.window = Some(WindowBox { x, y, w, h, maximized });
            }
        }
        cfg
    }

    pub fn save(&self) {
        let Some(parent) = self.path.parent() else {
            return;
        };
        if let Err(e) = fs::create_dir_all(parent) {
            util::log(format!("config: cannot create {}: {e}", parent.display()));
            return;
        }

        let mut out = String::new();
        out.push_str("# Rushcord configuration\n");
        if let Some(wb) = &self.window {
            out.push_str(&format!("window_x={}\n", wb.x));
            out.push_str(&format!("window_y={}\n", wb.y));
            out.push_str(&format!("window_w={}\n", wb.w));
            out.push_str(&format!("window_h={}\n", wb.h));
            out.push_str(&format!("maximized={}\n", if wb.maximized { 1 } else { 0 }));
        }
        out.push_str(&format!(
            "close_to_tray={}\n",
            if self.close_to_tray { 1 } else { 0 }
        ));

        let tmp = self.path.with_extension("ini.tmp");
        let wrote = fs::write(&tmp, out.as_bytes()).is_ok() && fs::rename(&tmp, &self.path).is_ok();
        if !wrote {
            let _ = fs::remove_file(&tmp);
            if let Err(e) = fs::write(&self.path, out.as_bytes()) {
                util::log(format!("config: cannot write {}: {e}", self.path.display()));
            }
        }
    }
}

fn parse_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}
