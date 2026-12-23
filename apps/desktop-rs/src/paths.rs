//! One place that answers "where does this program keep its files".
//!
//! Every setting, the mount's own record and the session token live under a
//! per-user directory. That directory is looked for under its **old** name
//! first, and only a machine that has never run the previous version gets the
//! new one.
//!
//! This is not tidiness. The directory holds `drive.json` and `session.json`,
//! and those hold the key this machine authenticates with, the bucket it is
//! mounted on and an open stream ticket. Creating a second directory beside the
//! first would hand every existing install an empty configuration: the drive
//! letter would come up pointing at nothing, the tray would report itself
//! signed out, and the person would conclude the product lost their settings
//! rather than that the program was renamed.
//!
//! The old directory is read, never moved or deleted, so downgrading a machine
//! still finds its configuration where it left it.

use std::path::PathBuf;

/// Where new installations put their files.
pub const DIR_NAME: &str = "CudBox";

/// Where installations from before the rename put theirs.
pub const LEGACY_DIR_NAME: &str = "CloudMi";

/// All names an existing installation may have used, newest legacy first.
pub const LEGACY_DIR_NAMES: [&str; 2] = ["CloudMi", "CudDrive"];

/// The per-user directory, preferring the one an existing install already uses.
pub fn app_dir() -> Option<PathBuf> {
    let base = dirs::config_dir()?;
    for name in LEGACY_DIR_NAMES {
        let legacy = base.join(name);
        if legacy.is_dir() {
            return Some(legacy);
        }
    }
    Some(base.join(DIR_NAME))
}

/// A path inside that directory.
pub fn in_app_dir(name: &str) -> Option<PathBuf> {
    Some(app_dir()?.join(name))
}

/// The header that names the space a request acts in.
///
/// Sent, never read — the service answers to this and to the older
/// `x-cloudmi-workspace` alike, and this is the one that can be changed from
/// here. The old name belongs to every client configured before the rename, so
/// the service keeps accepting it; this program stops sending it.
pub const WORKSPACE_HEADER: &str = "x-cuddrive-workspace";
