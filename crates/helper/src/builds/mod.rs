//! The build store: every fojo build this player has, side by side.
//!
//! ```text
//! <data dir>/builds/
//!   <bundle id>/   one sealed build, its manifest.json and manifest.sig in it
//!   mods/          kept for extra mods by hash; nothing writes it yet
//!   current        the everyday build's id
//!   pins.json      ids to keep through a gc
//!   dev.json       working trees, listed and otherwise left alone
//!   .partial/      fetches in progress; safe to wipe
//! ```
//!
//! Nothing leaves the store unless `gc` is asked for, and only `current`
//! moves `current`. Saves and pd.ini are not in here: every build shares
//! the one copy, and the store never writes it.

pub(crate) mod dossier;
pub(crate) mod fetch;
pub(crate) mod run;
mod unpack;

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, ensure, Context, Result};
use clap::Subcommand;
use serde::{Deserialize, Serialize};

use crate::store::write_atomic;
use dossier::{Channel, Keys, Manifest, MANIFEST, MANIFEST_SIG};
use fetch::Fetched;

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// List every build: id, label, platform, channel, pinned, current, size.
    List,
    /// Fetch a build listed in a signed index, check every file, and store it.
    Fetch {
        /// The whole build id, 64 hex digits.
        id: String,
        /// Address or path of the channel's index; its .sig is read beside it.
        #[arg(long)]
        index: String,
        /// Whose key must have signed it.
        #[arg(long, value_enum, default_value = "stable")]
        channel: Channel,
    },
    /// Check a stored build against its manifest, file by file.
    Check { id: String },
    /// Start a build's pd and wait for it; leaves with pd's exit status.
    /// Every build shares one save folder; `current` does not move.
    Run {
        /// `current`, or a stored build's id (or a front part only it has).
        which: String,
        /// The save folder (saves, pd.ini). Default: the one pd uses when
        /// given none, so every build shares it.
        #[arg(long)]
        savedir: Option<PathBuf>,
        /// The modlist to boot with, a name in the build's modlists.txt.
        #[arg(long)]
        modlist: Option<String>,
        /// Read every file against the manifest first.
        #[arg(long)]
        check: bool,
        /// Print what would start, and start nothing.
        #[arg(long)]
        dry_run: bool,
        /// Run a build no trusted key signed (a dev build, or any build
        /// until the keys exist). Without it such a build is refused.
        #[arg(long)]
        allow_unpublished: bool,
        /// Anything after `--` goes to pd as it is.
        #[arg(last = true)]
        pd_args: Vec<OsString>,
    },
    /// Print the everyday build's id, or set it.
    Current { id: Option<String> },
    /// Keep a build through every gc.
    Pin { id: String },
    /// Let gc have a build again.
    Unpin { id: String },
    /// Register a working tree as an unpublished build.
    #[command(subcommand)]
    Dev(DevCmd),
    /// Remove the builds that are neither pinned nor current.
    Gc {
        /// Say what would go, and remove nothing.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum DevCmd {
    /// List a folder beside the stored builds. It is never copied.
    Add {
        path: PathBuf,
        /// Default: the folder's name.
        #[arg(long)]
        label: Option<String>,
    },
    /// Stop listing a folder. The folder itself is left alone.
    Remove { path: PathBuf },
}

pub async fn run(data_dir: &Path, cmd: Cmd) -> Result<()> {
    let b = Builds::new(data_dir);
    match cmd {
        Cmd::List => print!("{}", b.table(&Keys::baked()?)?),
        Cmd::Fetch { id, index, channel } => {
            let keys = Keys::baked()?;
            let here = fetch::this_platform();
            match b.fetch(&id, &index, channel, &keys, &here).await? {
                Fetched::New => println!("stored {}", b.path(&id).display()),
                Fetched::AlreadyThere => println!("{} is already in the store", short(&id)),
            }
        }
        Cmd::Check { id } => {
            let id = b.find(&id)?;
            let m = b.check(&id)?;
            println!("ok {} {} files", short(&id), m.files.len());
        }
        Cmd::Run {
            which,
            savedir,
            modlist,
            check,
            dry_run,
            allow_unpublished,
            pd_args,
        } => {
            let save = match savedir {
                Some(d) => d,
                None => run::default_save_dir()?,
            };
            let here = fetch::this_platform();
            let l = b.launch(
                &which,
                &here,
                &save,
                modlist.as_deref(),
                pd_args,
                check,
                &Keys::baked()?,
                allow_unpublished,
            )?;
            if dry_run {
                println!("{}", run::describe(&l));
                return Ok(());
            }
            let code = run::spawn_and_wait(&l).await?;
            if code != 0 {
                std::process::exit(code);
            }
        }
        Cmd::Current { id: None } => match b.current()? {
            Some(id) => println!("{id}"),
            None => eprintln!("no current build"),
        },
        Cmd::Current { id: Some(id) } => {
            let id = b.find(&id)?;
            b.set_current(&id)?;
            println!("current is {}", short(&id));
        }
        Cmd::Pin { id } => {
            let id = b.find(&id)?;
            b.pin(&id)?;
            println!("pinned {}", short(&id));
        }
        Cmd::Unpin { id } => println!("unpinned {}", short(&b.unpin(&id)?)),
        Cmd::Dev(DevCmd::Add { path, label }) => {
            let t = b.dev_add(&path, label)?;
            println!("{} is {}", t.label, t.path);
        }
        Cmd::Dev(DevCmd::Remove { path }) => {
            let t = b.dev_remove(&path)?;
            println!("{} is no longer listed; its files are untouched", t.path);
        }
        Cmd::Gc { dry_run } => {
            let gone = b.gc(dry_run)?;
            let verb = if dry_run { "would remove" } else { "removed" };
            for (id, what) in &gone {
                println!("{verb} {} {what}", short(id));
            }
            if gone.is_empty() {
                println!("nothing to remove");
            }
        }
    }
    Ok(())
}

/// How an id is shown. Commands on stored builds take it back.
pub(crate) fn short(id: &str) -> &str {
    id.get(..12).unwrap_or(id)
}

fn is_id(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DevTree {
    pub label: String,
    pub path: String,
}

/// A stored build as `list` and the window show it.
#[derive(Debug, Clone)]
pub(crate) struct Entry {
    pub id: String,
    pub label: String,
    pub platform: String,
    /// stable, test, unpublished, unknown (signed by neither key), damaged
    pub channel: &'static str,
    pub pinned: bool,
    pub current: bool,
    pub size: String,
}

pub(crate) struct Builds {
    dir: PathBuf,
}

impl Builds {
    pub(crate) fn new(data_dir: &Path) -> Self {
        Self {
            dir: data_dir.join("builds"),
        }
    }

    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(id)
    }

    fn partial(&self) -> PathBuf {
        self.dir.join(".partial")
    }

    fn ids(&self) -> Result<Vec<String>> {
        let mut ids = Vec::new();
        let entries = match std::fs::read_dir(&self.dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(ids),
            r => r.with_context(|| format!("reading {}", self.dir.display()))?,
        };
        for e in entries {
            let e = e?;
            if let Some(name) = e.file_name().to_str().filter(|n| is_id(n)) {
                if e.file_type()?.is_dir() {
                    ids.push(name.to_string());
                }
            }
        }
        ids.sort();
        Ok(ids)
    }

    /// A stored build by its id, or by enough of its front to be the only one.
    pub(crate) fn find(&self, id: &str) -> Result<String> {
        only_match(self.ids()?, id, "in the store")
    }

    /// The manifest's bytes and contents, once its hash is the folder's name.
    fn manifest(&self, id: &str) -> Result<(Vec<u8>, Manifest)> {
        let p = self.path(id).join(MANIFEST);
        let raw = std::fs::read(&p).with_context(|| format!("reading {}", p.display()))?;
        ensure!(
            dossier::sha256_hex(&raw) == id,
            "{} is not the manifest this build came with",
            p.display()
        );
        let m = Manifest::parse(&raw).with_context(|| p.display().to_string())?;
        Ok((raw, m))
    }

    pub(crate) fn check(&self, id: &str) -> Result<Manifest> {
        let (_, m) = self.manifest(id)?;
        dossier::check_tree(&self.path(id), &m).with_context(|| format!("build {}", short(id)))?;
        Ok(m)
    }

    /// Every stored build, for `list` and the window. One damaged build
    /// is listed as damaged and does not hide the rest.
    pub(crate) fn entries(&self, keys: &Keys) -> Result<Vec<Entry>> {
        let (pins, current) = (self.pins()?, self.current()?);
        let mut out = Vec::new();
        for id in self.ids()? {
            let mut e = Entry {
                pinned: pins.contains(&id),
                current: current.as_ref() == Some(&id),
                label: "-".into(),
                platform: "-".into(),
                channel: "damaged",
                size: "-".into(),
                id,
            };
            if let Ok((raw, m)) = self.manifest(&e.id) {
                e.channel = match std::fs::read(self.path(&e.id).join(MANIFEST_SIG)) {
                    Err(_) => "unpublished",
                    Ok(sig) => keys.channel_of(&raw, &sig).map_or("unknown", |c| c.name()),
                };
                e.size = human(m.size());
                e.label = m.label;
                e.platform = m.platform;
            }
            out.push(e);
        }
        Ok(out)
    }

    /// One line per build, tab separated, then the registered trees.
    fn table(&self, keys: &Keys) -> Result<String> {
        let mut s = String::new();
        for e in self.entries(keys)? {
            s.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                short(&e.id),
                e.label,
                e.platform,
                e.channel,
                if e.pinned { "pinned" } else { "-" },
                if e.current { "current" } else { "-" },
                e.size,
            ));
        }
        for t in self.dev_trees()? {
            s.push_str(&format!(
                "dev\t{}\t-\tunpublished\t-\t-\t-\t{}\n",
                t.label, t.path
            ));
        }
        Ok(s)
    }

    pub(crate) fn current(&self) -> Result<Option<String>> {
        let p = self.dir.join("current");
        let Some(raw) = read_if_there(&p)? else {
            return Ok(None);
        };
        let id = String::from_utf8_lossy(&raw).trim().to_string();
        ensure!(is_id(&id), "{} does not hold a build id", p.display());
        Ok(Some(id))
    }

    /// Only the `current` command calls this: a join never moves it.
    pub(crate) fn set_current(&self, id: &str) -> Result<()> {
        write_atomic(
            &self.dir.join("current"),
            format!("{id}\n").as_bytes(),
            false,
        )
    }

    fn pins(&self) -> Result<BTreeSet<String>> {
        self.read_json("pins.json")
    }

    pub(crate) fn pin(&self, id: &str) -> Result<()> {
        let mut pins = self.pins()?;
        pins.insert(id.to_string());
        self.write_json("pins.json", &pins)
    }

    pub(crate) fn unpin(&self, id: &str) -> Result<String> {
        let mut pins = self.pins()?;
        let id = only_match(pins.iter().cloned().collect(), id, "pinned")?;
        pins.remove(&id);
        self.write_json("pins.json", &pins)?;
        Ok(id)
    }

    pub(crate) fn dev_trees(&self) -> Result<Vec<DevTree>> {
        self.read_json("dev.json")
    }

    fn dev_add(&self, path: &Path, label: Option<String>) -> Result<DevTree> {
        let full = std::fs::canonicalize(path).with_context(|| path.display().to_string())?;
        ensure!(full.is_dir(), "{} is not a folder", full.display());
        let label = label
            .or_else(|| Some(full.file_name()?.to_str()?.to_string()))
            .ok_or_else(|| anyhow!("{} needs a --label", full.display()))?;
        let path = full
            .to_str()
            .ok_or_else(|| anyhow!("{} is not a utf-8 path", full.display()))?
            .to_string();
        let mut trees = self.dev_trees()?;
        trees.retain(|t| t.path != path);
        let t = DevTree { label, path };
        trees.push(t.clone());
        trees.sort_by(|a, b| a.path.cmp(&b.path));
        self.write_json("dev.json", &trees)?;
        Ok(t)
    }

    fn dev_remove(&self, path: &Path) -> Result<DevTree> {
        // a tree that has since been deleted can still be named as it was listed
        let full = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let mut trees = self.dev_trees()?;
        let at = trees
            .iter()
            .position(|t| Path::new(&t.path) == full)
            .ok_or_else(|| anyhow!("{} is not registered", full.display()))?;
        let t = trees.remove(at);
        self.write_json("dev.json", &trees)?;
        Ok(t)
    }

    /// Remove what is neither pinned nor current; returns each id with its
    /// label and size. An unreadable pins.json or `current` stops it before
    /// anything goes.
    pub(crate) fn gc(&self, dry_run: bool) -> Result<Vec<(String, String)>> {
        let (pins, current) = (self.pins()?, self.current()?);
        let mut gone = Vec::new();
        for id in self.ids()? {
            if pins.contains(&id) || current.as_ref() == Some(&id) {
                continue;
            }
            let what = match self.manifest(&id) {
                Ok((_, m)) => format!("{} {} {}", m.label, m.platform, human(m.size())),
                Err(_) => "(damaged)".into(),
            };
            if !dry_run {
                // out of the store in one step, so a half-removed build is never listed
                let staging = Staging::new(self, &id)?;
                std::fs::rename(self.path(&id), staging.0.join("gone"))
                    .with_context(|| format!("removing {}", short(&id)))?;
                remove_tree(&staging.0).with_context(|| format!("removing {}", short(&id)))?;
            }
            gone.push((id, what));
        }
        Ok(gone)
    }

    fn read_json<T: Default + serde::de::DeserializeOwned>(&self, name: &str) -> Result<T> {
        let p = self.dir.join(name);
        match read_if_there(&p)? {
            None => Ok(T::default()),
            Some(raw) => {
                serde_json::from_slice(&raw).with_context(|| format!("{} is damaged", p.display()))
            }
        }
    }

    fn write_json<T: Serialize>(&self, name: &str, v: &T) -> Result<()> {
        let raw = dossier::canonical(&serde_json::to_value(v)?)?;
        write_atomic(&self.dir.join(name), &raw, false)
    }
}

/// A folder of its own under `.partial/`, gone again when this is dropped.
struct Staging(PathBuf);

impl Staging {
    fn new(b: &Builds, id: &str) -> Result<Self> {
        let n: u32 = rand::random();
        let dir = b.partial().join(format!("{}.{n:08x}", short(id)));
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        Ok(Self(dir))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = remove_tree(&self.0);
    }
}

fn remove_tree(dir: &Path) -> std::io::Result<()> {
    // windows will not delete a read-only file
    #[cfg(windows)]
    set_files_readonly(dir, false)?;
    std::fs::remove_dir_all(dir)
}

#[allow(clippy::permissions_set_readonly_false)]
fn set_files_readonly(dir: &Path, on: bool) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        if e.file_type()?.is_dir() {
            set_files_readonly(&e.path(), on)?;
        } else {
            let mut p = e.metadata()?.permissions();
            p.set_readonly(on);
            std::fs::set_permissions(e.path(), p)?;
        }
    }
    Ok(())
}

fn read_if_there(p: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(p) {
        Ok(raw) => Ok(Some(raw)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", p.display())),
    }
}

fn only_match(ids: Vec<String>, want: &str, place: &str) -> Result<String> {
    ensure!(!want.is_empty(), "that is not a build id");
    let mut hits = ids.into_iter().filter(|id| id.starts_with(want));
    match (hits.next(), hits.next()) {
        (Some(id), None) => Ok(id),
        (None, _) => bail!("no build {want} {place}"),
        _ => bail!("more than one build {place} starts with {want}"),
    }
}

fn human(bytes: u64) -> String {
    if bytes < 1_000_000 {
        format!("{:.1} kB", bytes as f64 / 1e3)
    } else {
        format!("{:.1} MB", bytes as f64 / 1e6)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Put an unpublished build straight into the store.
    fn plant(b: &Builds, label: &str) -> String {
        let raw = dossier::canonical(&json!({
            "format": "fojo-dossier/1", "label": label, "commit": "c", "platform": "p",
            "files": [{"path": "pd", "size": 2, "sha256": dossier::sha256_hex(b"pd")}],
        }))
        .unwrap();
        let id = dossier::sha256_hex(&raw);
        std::fs::create_dir_all(b.path(&id)).unwrap();
        std::fs::write(b.path(&id).join(MANIFEST), raw).unwrap();
        std::fs::write(b.path(&id).join("pd"), "pd").unwrap();
        id
    }

    #[test]
    fn empty_store() {
        let dir = tempfile::tempdir().unwrap();
        let b = Builds::new(dir.path());
        assert_eq!(b.table(&Keys::default()).unwrap(), "");
        assert_eq!(b.current().unwrap(), None);
        assert!(b.gc(false).unwrap().is_empty());
        assert!(b.find("").is_err());
    }

    #[test]
    fn check_names_each_difference() {
        let dir = tempfile::tempdir().unwrap();
        let b = Builds::new(dir.path());
        let id = plant(&b, "one");
        assert_eq!(b.find(short(&id)).unwrap(), id);
        b.check(&id).unwrap();

        std::fs::write(b.path(&id).join("pd"), "dp").unwrap();
        std::fs::write(b.path(&id).join("more"), "").unwrap();
        let e = format!("{:#}", b.check(&id).unwrap_err());
        assert!(
            e.contains("changed  pd") && e.contains("extra    more"),
            "{e}"
        );
        std::fs::remove_file(b.path(&id).join("pd")).unwrap();
        let e = format!("{:#}", b.check(&id).unwrap_err());
        assert!(e.contains("missing  pd"), "{e}");

        // a manifest rewritten to suit the files is some other build's
        let other = plant(&b, "two");
        std::fs::copy(b.path(&other).join(MANIFEST), b.path(&id).join(MANIFEST)).unwrap();
        assert!(b.check(&id).is_err());
        assert!(b.table(&Keys::default()).unwrap().contains("damaged"));
    }

    #[test]
    fn gc_stops_on_unreadable_pins() {
        let dir = tempfile::tempdir().unwrap();
        let b = Builds::new(dir.path());
        let id = plant(&b, "one");
        for name in ["pins.json", "current"] {
            std::fs::write(b.dir.join(name), "junk").unwrap();
            assert!(b.gc(false).is_err());
            assert!(b.path(&id).exists());
            std::fs::remove_file(b.dir.join(name)).unwrap();
        }
    }

    #[test]
    fn dev_trees_are_listed_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let tree = tempfile::tempdir().unwrap();
        std::fs::write(tree.path().join("wip.c"), "x").unwrap();
        let b = Builds::new(dir.path());
        b.dev_add(tree.path(), Some("old name".into())).unwrap();
        let t = b.dev_add(tree.path(), Some("fojo-net".into())).unwrap();
        assert_eq!(b.dev_trees().unwrap(), [t]);
        let table = b.table(&Keys::default()).unwrap();
        assert!(
            table.starts_with("dev\tfojo-net\t-\tunpublished"),
            "{table}"
        );

        b.gc(false).unwrap();
        assert_eq!(b.dev_trees().unwrap().len(), 1);
        b.dev_remove(tree.path()).unwrap();
        assert!(b.dev_remove(tree.path()).is_err());
        assert!(tree.path().join("wip.c").exists());
    }

    #[test]
    fn pins_and_current_survive_gc() {
        let dir = tempfile::tempdir().unwrap();
        let b = Builds::new(dir.path());
        let (pinned, current, loose) = (plant(&b, "a"), plant(&b, "b"), plant(&b, "c"));
        b.pin(&pinned).unwrap();
        b.set_current(&current).unwrap();
        assert_eq!(
            std::fs::read_to_string(b.dir.join("pins.json")).unwrap(),
            format!("[\"{pinned}\"]\n")
        );

        assert_eq!(b.gc(true).unwrap()[0].0, loose);
        assert_eq!(b.ids().unwrap().len(), 3);
        assert_eq!(b.gc(false).unwrap()[0].0, loose);
        assert!(!b.path(&loose).exists());
        assert!(b.path(&pinned).exists() && b.path(&current).exists());
        assert_eq!(std::fs::read_dir(b.partial()).unwrap().count(), 0);

        assert_eq!(b.unpin(short(&pinned)).unwrap(), pinned);
        assert_eq!(b.gc(false).unwrap()[0].0, pinned);
        assert_eq!(b.ids().unwrap(), [current]);
    }
}
