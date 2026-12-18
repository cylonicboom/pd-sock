//! `builds run`: start a stored build's pd and stay its parent until it exits.
//!
//! The helper is the process the player (or Steam) launched, and pd is its
//! child: a stop sent to the helper reaches pd, and the helper leaves with
//! pd's exit status. Nothing here moves `current`.
//!
//! Every build gets the same save folder, named on pd's command line, so no
//! build's own defaults decide where saves go. pd's flags are the ones
//! `fsInit` reads: `--savedir`, `--modlist`; a stored build needs no
//! `--basedir`, since pd prefers the `data/` beside its executable.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, ensure, Context, Result};

use super::dossier::{Keys, Manifest, MANIFEST_SIG};
use super::{short, Builds};

/// The folder pd itself picks for saves and pd.ini when it is given none:
/// `SDL_GetPrefPath("", <this>)` in `sysGetHomePath`. Kept here so a build
/// that renames it still finds the saves every other build uses.
const PD_PREF_APP: &str = "perfectdark-friends-of-joanna-v0.4";

/// What `run` will start, worked out before anything is started.
#[derive(Debug, PartialEq, Eq)]
pub struct Launch {
    pub id: String,
    pub exe: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
}

/// The shared save folder: the one pd picks by default on this machine.
pub fn default_save_dir() -> Result<PathBuf> {
    let base = directories::BaseDirs::new()
        .ok_or_else(|| anyhow!("no home folder to keep saves in; pass --savedir"))?;
    // SDL's pref path: Application Support on macOS, XDG data on Linux,
    // roaming AppData on Windows; the same folders data_dir() names
    Ok(base.data_dir().join(PD_PREF_APP))
}

/// pd's executable for a platform, as fojo's CI names it: `pd.<arch>`,
/// with `.exe` on Windows.
fn exe_name(platform: &str) -> Result<String> {
    let (arch, os) = platform
        .split_once('-')
        .filter(|(a, o)| !a.is_empty() && !o.is_empty())
        .ok_or_else(|| anyhow!("{platform:?} is not a platform"))?;
    Ok(match os {
        "windows" => format!("pd.{arch}.exe"),
        _ => format!("pd.{arch}"),
    })
}

/// Whether pd will see `flag` among `args`. pd compares without case.
fn has_flag(args: &[OsString], flag: &str) -> bool {
    args.iter()
        .any(|a| a.to_str().is_some_and(|a| a.eq_ignore_ascii_case(flag)))
}

impl Builds {
    /// `current`, or a stored build by its id or a front part of it.
    pub(crate) fn resolve(&self, which: &str) -> Result<String> {
        if which == "current" {
            return self.current()?.ok_or_else(|| {
                anyhow!("no current build: pick one with `fojo-helper builds current <id>`")
            });
        }
        self.find(which)
    }

    /// Work out the launch: which build, which file, which arguments.
    /// `check` reads every file against the manifest first; without it only
    /// the manifest itself is checked, so a launch costs no hashing.
    // each is one of the player's picks; a struct would only rename them
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn launch(
        &self,
        which: &str,
        here: &str,
        save_dir: &Path,
        modlist: Option<&str>,
        pd_args: Vec<OsString>,
        check: bool,
        keys: &Keys,
        allow_unpublished: bool,
    ) -> Result<Launch> {
        let id = self.resolve(which)?;
        let (raw, m) = self.manifest(&id)?;
        let m: Manifest = if check { self.check(&id)? } else { m };
        // no unsigned builds (her ruling, Dec 18): a build runs only when a
        // key this helper was built with signed its manifest, unless the
        // player opted in. Fetch checked the index; this checks the build
        // as it sits in the store now.
        if !allow_unpublished {
            let signed = std::fs::read(self.path(&id).join(MANIFEST_SIG))
                .ok()
                .and_then(|sig| keys.channel_of(&raw, &sig));
            ensure!(
                signed.is_some(),
                "build {} ({}) is unpublished: no key this fojo-helper trusts signed it. \
                 --allow-unpublished runs it anyway",
                short(&id),
                m.label
            );
        }
        ensure!(
            m.platform == here,
            "build {} ({}) is for {}, and this machine is {here}",
            short(&id),
            m.label,
            m.platform
        );
        let name = exe_name(&m.platform)?;
        ensure!(
            m.files.iter().any(|f| f.path == name),
            "build {} ({}) has no {name}",
            short(&id),
            m.label
        );

        let mut args = Vec::new();
        // pd takes the first of a flag it is given: the player's own wins,
        // and --portable means the player wants saves beside the build
        if !has_flag(&pd_args, "--savedir") && !has_flag(&pd_args, "--portable") {
            args.push("--savedir".into());
            args.push(save_dir.as_os_str().to_owned());
        }
        if let Some(list) = modlist {
            if has_flag(&pd_args, "--modlist") {
                bail!("--modlist is given twice: once to run and once to pd");
            }
            args.push("--modlist".into());
            args.push(list.into());
        }
        args.extend(pd_args);

        Ok(Launch {
            exe: self.path(&id).join(&name),
            id,
            args,
            // pd looks for pd.ini in the working folder too, and on Windows
            // saves there when it has no --savedir: make that the save folder
            cwd: save_dir.to_path_buf(),
        })
    }
}

/// Start pd and wait for it. Returns the code the helper should leave with.
pub async fn spawn_and_wait(l: &Launch) -> Result<i32> {
    std::fs::create_dir_all(&l.cwd).with_context(|| format!("creating {}", l.cwd.display()))?;
    let mut child = tokio::process::Command::new(&l.exe)
        .args(&l.args)
        .current_dir(&l.cwd)
        .spawn()
        .with_context(|| format!("starting {}", l.exe.display()))?;
    let status = wait(&mut child).await?;
    Ok(exit_code(status))
}

#[cfg(unix)]
async fn wait(child: &mut tokio::process::Child) -> Result<std::process::ExitStatus> {
    use tokio::signal::unix::{signal, SignalKind};
    let pid = child
        .id()
        .ok_or_else(|| anyhow!("pd ended before it could be watched"))?;
    // a stop meant for the game reaches the helper, the process that was
    // launched: hand it on and keep waiting, so pd's own status is the one
    // reported. Ctrl-C in a terminal reaches pd by itself (same process
    // group), so the helper only has to not die of it first.
    let mut term = signal(SignalKind::terminate())?;
    let mut hup = signal(SignalKind::hangup())?;
    let mut int = signal(SignalKind::interrupt())?;
    loop {
        tokio::select! {
            st = child.wait() => return Ok(st?),
            _ = term.recv() => forward(pid, libc::SIGTERM),
            _ = hup.recv() => forward(pid, libc::SIGHUP),
            _ = int.recv() => {}
        }
    }
}

#[cfg(unix)]
fn forward(pid: u32, sig: libc::c_int) {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return;
    };
    // SAFETY: kill(2) takes plain integers; the pid is our own child's,
    // and is not reaped until wait() returns
    if unsafe { libc::kill(pid, sig) } != 0 {
        tracing::warn!(
            "could not pass signal {sig} to pd: {}",
            std::io::Error::last_os_error()
        );
    }
}

#[cfg(not(unix))]
async fn wait(child: &mut tokio::process::Child) -> Result<std::process::ExitStatus> {
    Ok(child.wait().await?)
}

/// pd's exit code; a pd ended by a signal leaves the way a shell reports
/// it, 128 plus the signal.
fn exit_code(st: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = st.signal() {
            return 128 + sig;
        }
    }
    st.code().unwrap_or(1)
}

/// The launch as one line, for `--dry-run`.
pub fn describe(l: &Launch) -> String {
    let mut s = format!("in {}\n{}", l.cwd.display(), quote(l.exe.as_os_str()));
    for a in &l.args {
        s.push(' ');
        s.push_str(&quote(a));
    }
    s
}

fn quote(a: &OsStr) -> String {
    let a = a.to_string_lossy();
    if !a.is_empty()
        && a.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./:=+,@".contains(&b))
    {
        a.into_owned()
    } else {
        format!("'{}'", a.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builds::dossier::{self, MANIFEST};
    use serde_json::json;

    /// A stored build holding pd for `platform`.
    fn plant(b: &Builds, platform: &str, exe: &str) -> String {
        let raw = dossier::canonical(&json!({
            "format": "fojo-dossier/1", "label": "v1", "commit": "c", "platform": platform,
            "files": [{"path": exe, "size": 2, "sha256": dossier::sha256_hex(b"pd")}],
        }))
        .unwrap();
        let id = dossier::sha256_hex(&raw);
        std::fs::create_dir_all(b.path(&id)).unwrap();
        std::fs::write(b.path(&id).join(MANIFEST), raw).unwrap();
        std::fs::write(b.path(&id).join(exe), "pd").unwrap();
        id
    }

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn exe_names_match_ci() {
        assert_eq!(exe_name("x86_64-linux").unwrap(), "pd.x86_64");
        assert_eq!(exe_name("arm64-osx").unwrap(), "pd.arm64");
        assert_eq!(exe_name("x86_64-windows").unwrap(), "pd.x86_64.exe");
        assert!(exe_name("linux").is_err());
        assert!(exe_name("-linux").is_err());
    }

    #[test]
    fn current_runs_with_the_shared_save_folder() {
        let dir = tempfile::tempdir().unwrap();
        let b = Builds::new(dir.path());
        assert!(b
            .launch(
                "current",
                "arm64-osx",
                Path::new("/s"),
                None,
                vec![],
                false,
                &Keys::default(),
                true
            )
            .unwrap_err()
            .to_string()
            .contains("no current build"));

        let id = plant(&b, "arm64-osx", "pd.arm64");
        b.set_current(&id).unwrap();
        let l = b
            .launch(
                "current",
                "arm64-osx",
                Path::new("/s"),
                Some("aio"),
                os(&["--log"]),
                true,
                &Keys::default(),
                true,
            )
            .unwrap();
        assert_eq!(l.id, id);
        assert_eq!(l.exe, b.path(&id).join("pd.arm64"));
        assert_eq!(
            l.args,
            os(&["--savedir", "/s", "--modlist", "aio", "--log"])
        );
        assert_eq!(l.cwd, Path::new("/s"));

        // by id, the same build
        let by_id = b
            .launch(
                short(&id),
                "arm64-osx",
                Path::new("/s"),
                None,
                vec![],
                false,
                &Keys::default(),
                true,
            )
            .unwrap();
        assert_eq!(by_id.exe, l.exe);
    }

    #[test]
    fn the_players_flags_win() {
        let dir = tempfile::tempdir().unwrap();
        let b = Builds::new(dir.path());
        let id = plant(&b, "x86_64-linux", "pd.x86_64");
        let h = "x86_64-linux";
        let l = b
            .launch(
                &id,
                h,
                Path::new("/s"),
                None,
                os(&["--SaveDir", "/mine"]),
                false,
                &Keys::default(),
                true,
            )
            .unwrap();
        assert_eq!(l.args, os(&["--SaveDir", "/mine"]));
        let l = b
            .launch(
                &id,
                h,
                Path::new("/s"),
                None,
                os(&["--portable"]),
                false,
                &Keys::default(),
                true,
            )
            .unwrap();
        assert_eq!(l.args, os(&["--portable"]));
        assert!(b
            .launch(
                &id,
                h,
                Path::new("/s"),
                Some("a"),
                os(&["--modlist", "b"]),
                false,
                &Keys::default(),
                true
            )
            .is_err());
    }

    /// The manifest's signature, as a release ships it beside the manifest.
    fn sign_build(b: &Builds, id: &str, key: &ed25519_dalek::SigningKey) {
        use base64::Engine;
        use ed25519_dalek::Signer;
        let raw = std::fs::read(b.path(id).join(MANIFEST)).unwrap();
        let sig = base64::engine::general_purpose::STANDARD.encode(key.sign(&raw).to_bytes());
        std::fs::write(b.path(id).join(MANIFEST_SIG), format!("{sig}\n")).unwrap();
    }

    fn go(b: &Builds, id: &str, keys: &Keys, allow: bool) -> Result<Launch> {
        b.launch(
            id,
            "arm64-osx",
            Path::new("/s"),
            None,
            vec![],
            false,
            keys,
            allow,
        )
    }

    #[test]
    fn an_unsigned_build_is_refused_unless_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let b = Builds::new(dir.path());
        let id = plant(&b, "arm64-osx", "pd.arm64");
        let trusted = sockcore::ticket::keys::generate();
        let keys = Keys {
            stable: Some(trusted.verifying_key()),
            test: None,
        };

        let err = go(&b, &id, &keys, false).unwrap_err().to_string();
        assert!(err.contains("unpublished"), "{err}");
        assert!(err.contains("--allow-unpublished"), "{err}");
        assert!(go(&b, &id, &keys, true).is_ok());

        // signed, but by a key this helper doesn't hold
        sign_build(&b, &id, &sockcore::ticket::keys::generate());
        assert!(go(&b, &id, &keys, false).is_err());

        // signed by the trusted key
        sign_build(&b, &id, &trusted);
        assert!(go(&b, &id, &keys, false).is_ok());

        // no keys at all (every build, until the keys exist)
        assert!(go(&b, &id, &Keys::default(), false).is_err());
    }

    #[test]
    fn refuses_another_platform_or_no_pd() {
        let dir = tempfile::tempdir().unwrap();
        let b = Builds::new(dir.path());
        let linux = plant(&b, "x86_64-linux", "pd.x86_64");
        let e = b
            .launch(
                &linux,
                "arm64-osx",
                Path::new("/s"),
                None,
                vec![],
                false,
                &Keys::default(),
                true,
            )
            .unwrap_err();
        assert!(e.to_string().contains("is for x86_64-linux"), "{e}");

        let odd = plant(&b, "arm64-osx", "game");
        let e = b
            .launch(
                &odd,
                "arm64-osx",
                Path::new("/s"),
                None,
                vec![],
                false,
                &Keys::default(),
                true,
            )
            .unwrap_err();
        assert!(e.to_string().contains("has no pd.arm64"), "{e}");
    }

    #[test]
    fn check_catches_a_changed_pd() {
        let dir = tempfile::tempdir().unwrap();
        let b = Builds::new(dir.path());
        let id = plant(&b, "arm64-osx", "pd.arm64");
        std::fs::write(b.path(&id).join("pd.arm64"), "xx").unwrap();
        let s = Path::new("/s");
        assert!(b
            .launch(
                &id,
                "arm64-osx",
                s,
                None,
                vec![],
                true,
                &Keys::default(),
                true
            )
            .is_err());
        assert!(b
            .launch(
                &id,
                "arm64-osx",
                s,
                None,
                vec![],
                false,
                &Keys::default(),
                true
            )
            .is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn leaves_with_pds_status() {
        let dir = tempfile::tempdir().unwrap();
        let l = |script: &str| Launch {
            id: String::new(),
            exe: "/bin/sh".into(),
            args: os(&["-c", script]),
            cwd: dir.path().join("saves"),
        };
        assert_eq!(spawn_and_wait(&l("exit 0")).await.unwrap(), 0);
        assert_eq!(spawn_and_wait(&l("exit 7")).await.unwrap(), 7);
        assert_eq!(spawn_and_wait(&l("kill -TERM $$")).await.unwrap(), 128 + 15);
        // the save folder is made, and pd runs in it
        assert_eq!(spawn_and_wait(&l("test -d ../saves")).await.unwrap(), 0);
    }

    #[test]
    fn describe_quotes_what_needs_it() {
        let l = Launch {
            id: String::new(),
            exe: "/b/pd.arm64".into(),
            args: os(&["--savedir", "/Users/p/Application Support/x"]),
            cwd: "/c".into(),
        };
        assert_eq!(
            describe(&l),
            "in /c\n/b/pd.arm64 --savedir '/Users/p/Application Support/x'"
        );
    }
}
