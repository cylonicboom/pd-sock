//! Fetching a build: signed index, archive, manifest, then the store.
//! Every check happens under `.partial/`; a build appears in the store in
//! one rename, or not at all.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail, ensure, Context, Result};
use reqwest::Url;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::dossier::{self, Channel, Keys, Manifest, MANIFEST, MANIFEST_SIG};
use super::{human, is_id, short, unpack, Builds, Staging};

const INDEX_FORMAT: &str = "fojo-dossier-index/1";
/// Far over any index; only so a wrong address can't fill memory.
const INDEX_MAX: u64 = 64 << 20;

#[derive(Debug, Deserialize)]
struct Index {
    bundles: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
struct Entry {
    id: String,
    label: String,
    platform: String,
    archive: Archive,
}

#[derive(Debug, Deserialize)]
struct Archive {
    name: String,
    url: String,
    size: u64,
    sha256: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Fetched {
    New,
    AlreadyThere,
}

/// This machine as fojo's release artifacts name it (`foj-<arch>-<os>`).
pub fn this_platform() -> String {
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        a => a,
    };
    let os = match std::env::consts::OS {
        "macos" => "osx",
        o => o,
    };
    format!("{arch}-{os}")
}

#[derive(Debug, Clone)]
enum Source {
    File(PathBuf),
    Web(Url),
}

impl Source {
    /// An `http(s)://` or `file://` address, or a path.
    fn parse(s: &str) -> Result<Self> {
        if !s.contains("://") {
            return Ok(Source::File(s.into()));
        }
        let url = Url::parse(s).with_context(|| format!("{s:?} is not an address"))?;
        match url.scheme() {
            "http" | "https" => Ok(Source::Web(url)),
            "file" => url
                .to_file_path()
                .map(Source::File)
                .map_err(|_| anyhow!("{s:?} does not name a local file")),
            other => bail!("{other}:// is not an address this can fetch"),
        }
    }

    /// The signature beside it.
    fn sig(&self) -> Self {
        match self {
            Source::File(p) => {
                let mut p = p.clone().into_os_string();
                p.push(".sig");
                Source::File(p.into())
            }
            Source::Web(u) => {
                let mut u = u.clone();
                u.set_path(&format!("{}.sig", u.path()));
                Source::Web(u)
            }
        }
    }

    /// Hand the contents to `sink`, stopping as soon as they pass `max`.
    async fn read(&self, max: u64, mut sink: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let mut seen = 0;
        let mut take = |chunk: &[u8]| {
            seen += chunk.len() as u64;
            ensure!(seen <= max, "it is bigger than {max} bytes");
            sink(chunk)
        };
        match self {
            Source::File(p) => {
                use std::io::Read;
                let mut f = std::fs::File::open(p)?;
                let mut buf = vec![0; 1 << 16];
                loop {
                    match f.read(&mut buf)? {
                        0 => return Ok(()),
                        n => take(&buf[..n])?,
                    }
                }
            }
            Source::Web(url) => {
                // no limit on the whole download, only on it standing still
                let client = sockcore::http::with_env_ca_bundle(
                    reqwest::Client::builder()
                        .user_agent(concat!("fojo-helper/", env!("CARGO_PKG_VERSION")))
                        .connect_timeout(Duration::from_secs(30))
                        .read_timeout(Duration::from_secs(60)),
                )?
                .build()?;
                let mut r = client.get(url.clone()).send().await?.error_for_status()?;
                while let Some(chunk) = r.chunk().await? {
                    take(&chunk)?;
                }
                Ok(())
            }
        }
    }

    async fn bytes(&self, max: u64) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.read(max, |c| {
            out.extend_from_slice(c);
            Ok(())
        })
        .await
        .with_context(|| format!("fetching {self}"))?;
        Ok(out)
    }
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Source::File(p) => write!(f, "{}", p.display()),
            Source::Web(u) => write!(f, "{u}"),
        }
    }
}

impl Builds {
    /// Fetch build `id` for `platform` into the store. `keys` is
    /// `Keys::baked()` everywhere but in tests.
    pub async fn fetch(
        &self,
        id: &str,
        index: &str,
        channel: Channel,
        keys: &Keys,
        platform: &str,
    ) -> Result<Fetched> {
        ensure!(
            is_id(id),
            "{id:?} is not a whole build id (64 hex digits, lowercase)"
        );
        if self.path(id).exists() {
            return Ok(Fetched::AlreadyThere);
        }
        let key = keys.get(channel)?;

        let source = Source::parse(index)?;
        let raw = source.bytes(INDEX_MAX).await?;
        let sig = source.sig().bytes(4096).await?;
        dossier::verify(&raw, &sig, key)
            .with_context(|| format!("{source} is not signed by the {} key", channel.name()))?;
        let index: Index = dossier::parse_canonical(&raw, INDEX_FORMAT)
            .and_then(|v| Ok(serde_json::from_value(v)?))
            .with_context(|| format!("{source} is not a build index"))?;
        let entry = index
            .bundles
            .into_iter()
            .find(|e| e.id == id)
            .ok_or_else(|| anyhow!("{source} does not list build {}", short(id)))?;
        ensure!(
            entry.platform == platform,
            "build {} is for {}, and this machine is {platform}",
            short(id),
            entry.platform
        );
        let kind = unpack::Kind::of(&entry.archive.name)?;

        let staging = Staging::new(self, id)?;
        let archive = staging.0.join("archive");
        eprintln!(
            "fetching {} {} ({})",
            entry.label,
            entry.platform,
            human(entry.archive.size)
        );
        download(&entry.archive, &archive).await?;

        let dir = staging.0.join("unpacked");
        std::fs::create_dir(&dir)?;
        unpack::unpack(&archive, kind, &dir)?;
        let root = unpack::bundle_root(&dir)?;

        let raw = std::fs::read(root.join(MANIFEST))?;
        let manifest = Manifest::parse(&raw).context("the bundle's manifest")?;
        dossier::check_tree(&root, &manifest).context("the bundle")?;
        let sig = std::fs::read(root.join(MANIFEST_SIG))
            .map_err(|_| anyhow!("the bundle has no {MANIFEST_SIG}: it was released unsigned"))?;
        dossier::verify(&raw, &sig, key).with_context(|| {
            format!(
                "the bundle's manifest is not signed by the {} key",
                channel.name()
            )
        })?;
        let got = dossier::sha256_hex(&raw);
        ensure!(
            got == id,
            "the archive holds build {}, not {}",
            short(&got),
            short(id)
        );

        std::fs::create_dir_all(self.dir.join("mods"))?;
        super::set_files_readonly(&root, true)?;
        match std::fs::rename(&root, self.path(id)) {
            Ok(()) => Ok(Fetched::New),
            // another fetch of the same build got there first
            Err(_) if self.path(id).exists() => Ok(Fetched::AlreadyThere),
            Err(e) => Err(e).context("moving the build into the store"),
        }
    }
}

async fn download(a: &Archive, to: &Path) -> Result<()> {
    let source = Source::parse(&a.url)?;
    let mut out = std::fs::File::create(to)?;
    let (mut hash, mut size) = (Sha256::new(), 0);
    source
        .read(a.size, |c| {
            hash.update(c);
            size += c.len() as u64;
            Ok(out.write_all(c)?)
        })
        .await
        .with_context(|| format!("fetching {source}"))?;
    ensure!(
        size == a.size,
        "{source} is {size} bytes, and the index says {}",
        a.size
    );
    ensure!(
        dossier::hex(hash.finalize().as_slice()) == a.sha256,
        "{source} is not the archive the index lists: its sha256 differs"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::{json, Value};
    use std::collections::BTreeMap;
    use unpack::Kind;

    const HERE: &str = "x86_64-linux";

    fn sign(key: &SigningKey, bytes: &[u8]) -> Vec<u8> {
        let sig = key.sign(bytes).to_bytes();
        let b64 = base64::engine::general_purpose::STANDARD.encode(sig);
        format!("{b64}\n").into_bytes()
    }

    /// A bundle as a release ships it: path -> contents, manifest included.
    struct Bundle {
        id: String,
        files: BTreeMap<String, Vec<u8>>,
    }

    fn bundle(label: &str, key: &SigningKey) -> Bundle {
        let mut files = BTreeMap::from([
            ("data/x".to_string(), b"mod content".to_vec()),
            ("pd.x86_64".to_string(), label.as_bytes().to_vec()),
        ]);
        let rows: Vec<Value> = files
            .iter()
            .map(|(p, b)| {
                let mut row = json!({"path": p, "size": b.len(), "sha256": dossier::sha256_hex(b)});
                if p.starts_with("pd") {
                    row["exec"] = json!(true);
                }
                row
            })
            .collect();
        let raw = dossier::canonical(&json!({
            "format": "fojo-dossier/1", "label": label, "commit": "abc",
            "platform": HERE, "files": rows,
        }))
        .unwrap();
        let id = dossier::sha256_hex(&raw);
        files.insert(MANIFEST_SIG.into(), sign(key, &raw));
        files.insert(MANIFEST.into(), raw);
        Bundle { id, files }
    }

    fn mode(path: &str) -> u32 {
        if path.contains("/pd") {
            0o755
        } else {
            0o644
        }
    }

    /// A tar entry written by hand, so a name tar's own writer refuses can be tried.
    fn tar_entry(t: &mut tar::Builder<Vec<u8>>, name: &str, kind: tar::EntryType, body: &[u8]) {
        let mut h = tar::Header::new_ustar();
        h.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        h.set_entry_type(kind);
        h.set_mode(mode(name));
        h.set_size(body.len() as u64);
        if kind.is_symlink() {
            h.set_link_name("/etc/passwd").unwrap();
        }
        h.set_cksum();
        t.append(&h, body).unwrap();
    }

    fn tar_of(b: &Bundle) -> tar::Builder<Vec<u8>> {
        let mut t = tar::Builder::new(Vec::new());
        tar_entry(&mut t, "foj-v1/", tar::EntryType::Directory, b"");
        for (p, body) in &b.files {
            tar_entry(
                &mut t,
                &format!("foj-v1/{p}"),
                tar::EntryType::Regular,
                body,
            );
        }
        t
    }

    fn gz(t: tar::Builder<Vec<u8>>) -> Vec<u8> {
        let mut w = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        w.write_all(&t.into_inner().unwrap()).unwrap();
        w.finish().unwrap()
    }

    fn pack(b: &Bundle, kind: Kind) -> Vec<u8> {
        match kind {
            Kind::TarGz => gz(tar_of(b)),
            Kind::TarXz => {
                let mut out = Vec::new();
                let tar = tar_of(b).into_inner().unwrap();
                lzma_rs::xz_compress(&mut tar.as_slice(), &mut out).unwrap();
                out
            }
            Kind::Zip => {
                let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
                for (p, body) in &b.files {
                    let name = format!("foj-v1/{p}");
                    z.start_file(&name, zip_opts(mode(&name))).unwrap();
                    z.write_all(body).unwrap();
                }
                z.finish().unwrap().into_inner()
            }
        }
    }

    fn zip_opts(mode: u32) -> zip::write::SimpleFileOptions {
        zip::write::SimpleFileOptions::default().unix_permissions(mode)
    }

    /// A store, and a shelf of archives with one signed index over them.
    struct Rig {
        dir: tempfile::TempDir,
        stable: SigningKey,
        test: SigningKey,
        entries: Vec<Value>,
    }

    impl Rig {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().unwrap(),
                stable: sockcore::ticket::keys::generate(),
                test: sockcore::ticket::keys::generate(),
                entries: Vec::new(),
            }
        }

        fn keys(&self) -> Keys {
            Keys {
                stable: Some(self.stable.verifying_key()),
                test: Some(self.test.verifying_key()),
            }
        }

        fn store(&self) -> Builds {
            Builds::new(&self.dir.path().join("data"))
        }

        fn index(&self) -> String {
            self.dir.path().join("index.json").display().to_string()
        }

        fn sign_index(&self, key: &SigningKey) {
            let raw = dossier::canonical(
                &json!({"format": "fojo-dossier-index/1", "bundles": self.entries}),
            )
            .unwrap();
            std::fs::write(self.index(), &raw).unwrap();
            std::fs::write(self.index() + ".sig", sign(key, &raw)).unwrap();
        }

        /// Shelve an archive under `id` and sign the index with the stable key.
        fn shelve(&mut self, id: &str, ext: &str, archive: &[u8]) {
            let name = format!("foj-{}{ext}", self.entries.len());
            let path = self.dir.path().join(&name);
            std::fs::write(&path, archive).unwrap();
            self.entries.push(json!({
                "id": id, "label": "v1", "commit": "abc", "platform": HERE,
                "archive": {
                    "name": name, "url": Url::from_file_path(&path).unwrap().as_str(),
                    "size": archive.len(), "sha256": dossier::sha256_hex(archive),
                },
                "manifest_url": "",
            }));
            self.sign_index(&self.stable);
        }

        async fn fetch(&self, id: &str) -> Result<Fetched> {
            self.fetch_from(id, &self.index(), Channel::Stable).await
        }

        async fn fetch_from(&self, id: &str, index: &str, c: Channel) -> Result<Fetched> {
            self.store().fetch(id, index, c, &self.keys(), HERE).await
        }

        /// The fetch is refused, says `why`, and leaves the store as it was.
        async fn refused(&self, id: &str, why: &str) {
            let e = format!("{:#}", self.fetch(id).await.unwrap_err());
            assert!(e.contains(why), "{e}");
            self.assert_empty();
        }

        fn assert_empty(&self) {
            assert!(self.store().ids().unwrap().is_empty());
            let left = std::fs::read_dir(self.store().partial()).map_or(0, |d| d.count());
            assert_eq!(left, 0, "left something in .partial");
            assert!(!self.dir.path().join("x").exists());
        }
    }

    #[tokio::test]
    async fn fetch_seals_checks_and_lists() {
        for (kind, ext) in [
            (Kind::TarGz, ".tar.gz"),
            (Kind::TarXz, ".tar.xz"),
            (Kind::Zip, ".zip"),
        ] {
            let mut r = Rig::new();
            let b = bundle("v1", &r.stable);
            r.shelve(&b.id, ext, &pack(&b, kind));
            assert_eq!(r.fetch(&b.id).await.unwrap(), Fetched::New);
            let s = r.store();
            s.check(&b.id).unwrap();
            let want = format!(
                "{}\tv1\t{HERE}\tstable\t-\t-\t0.0 kB\n",
                super::short(&b.id)
            );
            assert_eq!(s.table(&r.keys()).unwrap(), want);
            for f in ["pd.x86_64", "data/x", MANIFEST, MANIFEST_SIG] {
                let md = std::fs::metadata(s.path(&b.id).join(f)).unwrap();
                assert!(md.permissions().readonly(), "{f}");
            }
            assert_eq!(std::fs::read_dir(s.partial()).unwrap().count(), 0);

            // again, with the shelf gone: it is already here
            std::fs::remove_file(r.index()).unwrap();
            assert_eq!(r.fetch(&b.id).await.unwrap(), Fetched::AlreadyThere);
            assert_eq!(s.ids().unwrap(), [b.id]);
        }
    }

    #[tokio::test]
    async fn a_changed_byte_is_refused_at_the_manifest() {
        let mut r = Rig::new();
        let mut b = bundle("v1", &r.stable);
        b.files.get_mut("data/x").unwrap()[0] ^= 1;
        r.shelve(&b.id, ".tar.gz", &pack(&b, Kind::TarGz));
        r.refused(&b.id, "changed  data/x").await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_lost_exec_bit_is_refused() {
        let mut r = Rig::new();
        let b = bundle("v1", &r.stable);
        let mut t = tar::Builder::new(Vec::new());
        for (p, body) in &b.files {
            // at the top of the archive, where mode() gives pd no exec bit
            tar_entry(&mut t, p, tar::EntryType::Regular, body);
        }
        r.shelve(&b.id, ".tar.gz", &gz(t));
        r.refused(&b.id, "mode     pd.x86_64").await;
    }

    #[tokio::test]
    async fn an_archive_the_index_does_not_describe_is_refused() {
        let mut r = Rig::new();
        let b = bundle("v1", &r.stable);
        let good = pack(&b, Kind::TarGz);
        r.shelve(&b.id, ".tar.gz", &good);
        let path = r.dir.path().join("foj-0.tar.gz");
        let mut bad = good.clone();
        *bad.last_mut().unwrap() ^= 1;
        std::fs::write(&path, &bad).unwrap();
        r.refused(&b.id, "sha256 differs").await;
        std::fs::write(&path, &good[1..]).unwrap();
        r.refused(&b.id, "the index says").await;
        bad.push(0);
        std::fs::write(&path, &bad).unwrap();
        r.refused(&b.id, "bigger than").await;
    }

    #[tokio::test]
    async fn each_channel_has_its_own_key() {
        let mut r = Rig::new();
        let b = bundle("v1", &r.stable);
        r.shelve(&b.id, ".tar.gz", &pack(&b, Kind::TarGz));
        let e = r.fetch_from(&b.id, &r.index(), Channel::Test).await;
        assert!(format!("{:#}", e.unwrap_err()).contains("not signed by the test key"));
        r.sign_index(&r.test);
        r.refused(&b.id, "not signed by the stable key").await;
        r.sign_index(&sockcore::ticket::keys::generate());
        r.refused(&b.id, "not signed by the stable key").await;

        // a test index does not vouch for a bundle the stable key signed
        r.sign_index(&r.test);
        let e = r.fetch_from(&b.id, &r.index(), Channel::Test).await;
        assert!(format!("{:#}", e.unwrap_err()).contains("manifest is not signed by the test key"));
        r.assert_empty();
    }

    #[tokio::test]
    async fn an_archive_of_another_build_is_refused() {
        let mut r = Rig::new();
        let (a, b) = (bundle("v1", &r.stable), bundle("v2", &r.stable));
        r.shelve(&a.id, ".tar.gz", &pack(&b, Kind::TarGz));
        r.refused(&a.id, "the archive holds build").await;
        r.refused(&b.id, "does not list").await;
    }

    #[tokio::test]
    async fn another_machines_build_is_refused() {
        let mut r = Rig::new();
        let b = bundle("v1", &r.stable);
        r.shelve(&b.id, ".tar.gz", &pack(&b, Kind::TarGz));
        r.entries[0]["platform"] = json!("arm64-osx");
        r.sign_index(&r.stable);
        r.refused(&b.id, "is for arm64-osx").await;
    }

    #[tokio::test]
    async fn nothing_unpacks_outside_or_through_a_link() {
        use tar::EntryType::{Fifo, Link, Regular, Symlink};
        for (name, kind, why) in [
            ("../x", Regular, "plain path"),
            ("foj-v1/../../x", Regular, "plain path"),
            ("/tmp/x", Regular, "plain path"),
            ("foj-v1/l", Symlink, "not a plain file"),
            ("foj-v1/l", Link, "not a plain file"),
            ("foj-v1/l", Fifo, "not a plain file"),
        ] {
            let mut r = Rig::new();
            let b = bundle("v1", &r.stable);
            let mut t = tar_of(&b);
            tar_entry(&mut t, name, kind, b"");
            r.shelve(&b.id, ".tar.gz", &gz(t));
            r.refused(&b.id, why).await;
        }

        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        z.start_file("../x", zip_opts(0o644)).unwrap();
        let dotdot = z.finish().unwrap().into_inner();
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        z.add_symlink("foj-v1/l", "/etc/passwd", zip_opts(0o777))
            .unwrap();
        let link = z.finish().unwrap().into_inner();
        for (archive, why) in [(dotdot, "plain path"), (link, "not a plain file")] {
            let mut r = Rig::new();
            let b = bundle("v1", &r.stable);
            r.shelve(&b.id, ".zip", &archive);
            r.refused(&b.id, why).await;
        }
    }

    #[tokio::test]
    async fn no_key_no_fetch() {
        let mut r = Rig::new();
        let b = bundle("v1", &r.stable);
        r.shelve(&b.id, ".tar.gz", &pack(&b, Kind::TarGz));
        for c in [Channel::Stable, Channel::Test] {
            let none = Keys::default();
            let e = r.store().fetch(&b.id, &r.index(), c, &none, HERE).await;
            let e = e.unwrap_err().to_string();
            assert!(e.contains(&format!("no {} key", c.name())), "{e}");
        }
        r.assert_empty();
    }

    #[tokio::test]
    async fn fetch_leaves_current_and_gc_keeps_it() {
        let mut r = Rig::new();
        let all: Vec<_> = ["v1", "v2", "v3"].map(|l| bundle(l, &r.stable)).into();
        for b in &all {
            r.shelve(&b.id, ".tar.gz", &pack(b, Kind::TarGz));
        }
        let s = r.store();
        r.fetch(&all[0].id).await.unwrap();
        assert_eq!(s.current().unwrap(), None);
        s.set_current(&all[0].id).unwrap();
        r.fetch(&all[1].id).await.unwrap();
        r.fetch(&all[2].id).await.unwrap();
        assert_eq!(s.current().unwrap().as_ref(), Some(&all[0].id));

        // sealed, read-only builds go like any other
        s.pin(&all[1].id).unwrap();
        assert_eq!(s.gc(false).unwrap()[0].0, all[2].id);
        s.check(&all[0].id).unwrap();
        s.check(&all[1].id).unwrap();
        assert_eq!(s.ids().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn fetch_over_http() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut r = Rig::new();
        let b = bundle("v1", &r.stable);
        r.shelve(&b.id, ".tar.gz", &pack(&b, Kind::TarGz));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        // the archive's address redirects, as a GitHub release's does
        r.entries[0]["archive"]["url"] = json!(format!("{base}/moved/foj-0.tar.gz"));
        r.sign_index(&r.stable);
        let root = r.dir.path().to_path_buf();
        tokio::spawn(async move {
            loop {
                let (mut s, _) = l.accept().await.unwrap();
                let mut req = vec![0; 4096];
                let n = s.read(&mut req).await.unwrap();
                let req = String::from_utf8_lossy(&req[..n]).into_owned();
                let path = req.split(' ').nth(1).unwrap();
                let (head, body) = match path.strip_prefix("/moved") {
                    Some(to) => (format!("302 Found\r\nLocation: {to}"), vec![]),
                    None => match std::fs::read(root.join(&path[1..])) {
                        Ok(body) => ("200 OK".into(), body),
                        Err(_) => ("404 Not Found".into(), vec![]),
                    },
                };
                let head = format!(
                    "HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                s.write_all(head.as_bytes()).await.unwrap();
                s.write_all(&body).await.unwrap();
            }
        });
        let nope = format!("{base}/nope.json");
        assert!(r.fetch_from(&b.id, &nope, Channel::Stable).await.is_err());
        r.assert_empty();
        let index = format!("{base}/index.json");
        r.fetch_from(&b.id, &index, Channel::Stable).await.unwrap();
        r.store().check(&b.id).unwrap();
    }

    #[test]
    fn sources() {
        let sig = |s: &str| Source::parse(s).unwrap().sig().to_string();
        assert_eq!(sig("a/stable.json"), "a/stable.json.sig");
        assert_eq!(sig("https://h/s.json?v=1"), "https://h/s.json.sig?v=1");
        assert!(Source::parse("ftp://h/x").is_err());
        assert!(Kind::of("foj.flatpak").is_err());
    }
}
