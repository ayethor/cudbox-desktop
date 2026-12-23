use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tao::window::Window;

/// Where the window was last time.
///
/// Small, but it is the difference between a program and a shortcut: an
/// application that opens at the size you left it feels like it belongs to the
/// desktop, and one that opens at a default every time feels like a web page.
#[derive(Debug, Serialize, Deserialize)]
pub struct WindowState {
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            width: 1280.0,
            height: 820.0,
            maximized: false,
        }
    }
}

fn path() -> Option<PathBuf> {
    let base = dirs::data_local_dir()?;
    let dir = base.join("CudBox");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("window.json"))
}

fn legacy_path() -> Option<PathBuf> {
    let base = dirs::data_local_dir()?;
    for name in ["CudDrive", "CloudMi"] {
        let p = base.join(name).join("window.json");
        if p.exists() {
            return Some(p);
        }
    }
    None
}

impl WindowState {
    pub fn load() -> Self {
        let Some(p) = path().or_else(legacy_path) else {
            return Self::default();
        };
        let Ok(raw) = std::fs::read_to_string(p) else {
            return Self::default();
        };
        let saved: Self = serde_json::from_str(&raw).unwrap_or_default();

        /*
        A saved size is only usable if it still fits on a screen.

        Unplugging the second monitor is the ordinary way this goes wrong: the
        window reopens at coordinates nothing displays any more, and from the
        outside the program simply does not start. Clamping to something sane
        costs two comparisons and removes the whole class of it.
        */
        Self {
            width: saved.width.clamp(880.0, 7680.0),
            height: saved.height.clamp(600.0, 4320.0),
            maximized: saved.maximized,
        }
    }

    pub fn save(&self) {
        let Some(p) = path() else { return };
        if let Ok(raw) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(p, raw);
        }
    }
}

impl From<&Window> for WindowState {
    fn from(window: &Window) -> Self {
        let size = window.inner_size().to_logical::<f64>(window.scale_factor());
        let maximized = window.is_maximized();

        // A maximized window reports the screen's size, and saving that means
        // un-maximizing later restores to full-screen-but-floating, which is
        // not where anybody left it. So the remembered size is the one from
        // before, and only the flag changes.
        if maximized {
            let previous = Self::load();
            return Self {
                width: previous.width,
                height: previous.height,
                maximized: true,
            };
        }

        Self {
            width: size.width,
            height: size.height,
            maximized: false,
        }
    }
}
