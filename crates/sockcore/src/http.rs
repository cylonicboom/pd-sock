//! The one HTTP knob every service shares: extra trust roots, for a LAN
//! stack signed by a private CA (`lan/` in this repo, mkcert).
//!
//! `SOCK_CA_BUNDLE=<pem>` is read by auth, and by fojo-seam's sidecar and
//! helper alike;
//! `FOJO_CA_BUNDLE`, its first name, still works when the new one is unset.
//! Unset, the services trust exactly what they trust today (webpki roots)
//! and nothing here runs. It is additive: the public roots stay.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub const CA_BUNDLE_ENV: &str = "SOCK_CA_BUNDLE";
/// What fojo's stacks set. Read when [`CA_BUNDLE_ENV`] is not.
pub const CA_BUNDLE_ENV_FOJO: &str = "FOJO_CA_BUNDLE";

/// The bundle named by `SOCK_CA_BUNDLE`, or else `FOJO_CA_BUNDLE`, if any.
pub fn ca_bundle_from_env() -> Option<PathBuf> {
    ca_bundle_from(|k| std::env::var_os(k))
}

fn ca_bundle_from(get: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    [CA_BUNDLE_ENV, CA_BUNDLE_ENV_FOJO]
        .into_iter()
        .find_map(|k| get(k).filter(|v| !v.is_empty()))
        .map(PathBuf::from)
}

/// Add every certificate in the PEM bundle at `path` as a trust root.
pub fn with_ca_bundle(
    builder: reqwest::ClientBuilder,
    path: Option<&Path>,
) -> Result<reqwest::ClientBuilder> {
    let Some(path) = path else {
        return Ok(builder);
    };
    let pem = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let certs = reqwest::Certificate::from_pem_bundle(&pem)
        .with_context(|| format!("{} is not a PEM certificate bundle", path.display()))?;
    anyhow::ensure!(
        !certs.is_empty(),
        "{} holds no certificates",
        path.display()
    );
    tracing::info!(path = %path.display(), certs = certs.len(), "extra trust roots");
    Ok(certs
        .into_iter()
        .fold(builder, |b, c| b.add_root_certificate(c)))
}

/// `with_ca_bundle` driven by the environment.
pub fn with_env_ca_bundle(builder: reqwest::ClientBuilder) -> Result<reqwest::ClientBuilder> {
    with_ca_bundle(builder, ca_bundle_from_env().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn none_is_a_no_op() {
        with_ca_bundle(reqwest::Client::builder(), None)
            .unwrap()
            .build()
            .unwrap();
    }

    #[test]
    fn the_new_name_wins_and_the_old_one_still_works() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| std::ffi::OsString::from(v))
            }
        };
        assert_eq!(ca_bundle_from(env(&[])), None);
        assert_eq!(
            ca_bundle_from(env(&[("FOJO_CA_BUNDLE", "/old.pem")])),
            Some(PathBuf::from("/old.pem"))
        );
        assert_eq!(
            ca_bundle_from(env(&[
                ("FOJO_CA_BUNDLE", "/old.pem"),
                ("SOCK_CA_BUNDLE", "/new.pem")
            ])),
            Some(PathBuf::from("/new.pem"))
        );
        assert_eq!(
            ca_bundle_from(env(&[
                ("SOCK_CA_BUNDLE", ""),
                ("FOJO_CA_BUNDLE", "/old.pem")
            ])),
            Some(PathBuf::from("/old.pem"))
        );
    }

    #[test]
    fn missing_or_junk_bundle_is_an_error() {
        assert!(with_ca_bundle(
            reqwest::Client::builder(),
            Some(Path::new("/nonexistent.pem"))
        )
        .is_err());
        let f = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(f.path(), "not a pem").unwrap();
        assert!(with_ca_bundle(reqwest::Client::builder(), Some(f.path())).is_err());
    }
}
