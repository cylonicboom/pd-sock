//! What the launcher remembers between launches: `launcher.json` in the
//! helper's data dir, beside the build store. Not pd's settings (those are
//! pd.ini, in the save folder) and nothing secret.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::store::write_atomic;

pub const PREFS_FILE: &str = "launcher.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prefs {
    /// The advanced switch: shows Builds (ruled Dec 17, "behind an
    /// advanced switch").
    #[serde(default)]
    pub advanced: bool,
    /// Host: off the master list and the router.
    #[serde(default)]
    pub host_quiet: bool,
    /// Host: players must be signed in.
    #[serde(default)]
    pub host_signin: bool,
    /// The save folder, when the player chose one; else pd's own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub savedir: Option<PathBuf>,
    /// The modlist pd boots with, when one was picked; else the build's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modlist: Option<String>,
    /// The current build the player was last told about, for the notice
    /// shown once after `current` changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_current: Option<String>,
    /// Run builds no trusted key signed. Off: such a build is refused
    /// (ruled Dec 18, "no unsigned builds"). No control on any screen yet.
    #[serde(default)]
    pub allow_unpublished: bool,
}

impl Prefs {
    /// A missing file is the defaults; a damaged one is too, with a warning,
    /// so a bad file never keeps the launcher from opening.
    pub fn load(dir: &Path) -> Self {
        let p = dir.join(PREFS_FILE);
        match std::fs::read(&p) {
            Err(_) => Self::default(),
            Ok(raw) => serde_json::from_slice(&raw).unwrap_or_else(|e| {
                tracing::warn!("{} is damaged, using defaults: {e}", p.display());
                Self::default()
            }),
        }
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        let mut raw = serde_json::to_vec_pretty(self)?;
        raw.push(b'\n');
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        write_atomic(&dir.join(PREFS_FILE), &raw, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_damage() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Prefs::load(dir.path()), Prefs::default());
        let p = Prefs {
            advanced: true,
            modlist: Some("aio".into()),
            ..Default::default()
        };
        p.save(dir.path()).unwrap();
        assert_eq!(Prefs::load(dir.path()), p);
        std::fs::write(dir.path().join(PREFS_FILE), "{").unwrap();
        assert_eq!(Prefs::load(dir.path()), Prefs::default());
    }
}
