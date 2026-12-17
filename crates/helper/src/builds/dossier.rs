//! Reading what fojo's `tools/ci/dossier.py` writes: manifests, the bundle
//! id, and ed25519 signatures. The byte forms are that tool's; this only
//! has to agree with it.
//!
//! The bundle id is the sha256 of the manifest's exact bytes, so a file
//! that is not in the one canonical form is refused rather than re-read.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use clap::ValueEnum;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const MANIFEST: &str = "manifest.json";
pub const MANIFEST_SIG: &str = "manifest.sig";
const FORMAT: &str = "fojo-dossier/1";

/// The public halves of the dossier keys, 64 hex digits each, as
/// `dossier.py pubhex` prints them. pd carries the same two in
/// `netbuildkeys.h`. Empty until the keys exist: nothing verifies against an
/// empty key, so nothing can be fetched from that channel.
const STABLE_KEY: &str = "";
const TEST_KEY: &str = "";

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Channel {
    Stable,
    Test,
}

impl Channel {
    pub fn name(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Test => "test",
        }
    }
}

/// One key per channel, so a leaked test key cannot vouch for a stable build.
#[derive(Debug, Clone, Default)]
pub struct Keys {
    pub stable: Option<VerifyingKey>,
    pub test: Option<VerifyingKey>,
}

impl Keys {
    /// The keys this binary was built with. No flag or variable changes them.
    pub fn baked() -> Result<Self> {
        Ok(Self {
            stable: key_from_hex(STABLE_KEY).context("the built-in stable key")?,
            test: key_from_hex(TEST_KEY).context("the built-in test key")?,
        })
    }

    pub fn get(&self, channel: Channel) -> Result<&VerifyingKey> {
        match channel {
            Channel::Stable => self.stable.as_ref(),
            Channel::Test => self.test.as_ref(),
        }
        .ok_or_else(|| {
            anyhow!(
                "this fojo-helper has no {} key, so it can't trust anything from the {0} channel",
                channel.name()
            )
        })
    }

    /// Whose signature this is. The manifest leaves its channel out on
    /// purpose (promoting a build must not change its id); the key that
    /// signed it still says.
    pub fn channel_of(&self, bytes: &[u8], sig: &[u8]) -> Option<Channel> {
        [Channel::Stable, Channel::Test]
            .into_iter()
            .find(|c| self.get(*c).is_ok_and(|k| verify(bytes, sig, k).is_ok()))
    }
}

fn key_from_hex(hex: &str) -> Result<Option<VerifyingKey>> {
    if hex.is_empty() {
        return Ok(None);
    }
    let raw = sockcore::pass::hex32(hex).ok_or_else(|| anyhow!("not 64 hex digits"))?;
    Ok(Some(VerifyingKey::from_bytes(&raw)?))
}

/// Check a `.sig` file's contents (one line of base64) over `bytes`.
pub fn verify(bytes: &[u8], sig: &[u8], key: &VerifyingKey) -> Result<()> {
    let raw = STANDARD
        .decode(sig.trim_ascii())
        .context("the signature is not base64")?;
    let sig = Signature::from_slice(&raw)
        .map_err(|_| anyhow!("the signature is {} bytes, not 64", raw.len()))?;
    key.verify_strict(bytes, &sig)
        .map_err(|_| anyhow!("the signature is not this key's"))
}

/// `json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=True)`
/// plus a newline. Numbers are sizes: whole and never negative.
pub fn canonical(v: &Value) -> Result<Vec<u8>> {
    let mut out = String::new();
    write_canonical(v, &mut out)?;
    out.push('\n');
    Ok(out.into_bytes())
}

fn write_canonical(v: &Value, out: &mut String) -> Result<()> {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            let n = n.as_u64().ok_or_else(|| anyhow!("{n} is not a size"))?;
            out.push_str(&n.to_string());
        }
        Value::String(s) => write_string(s, out),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(x, out)?;
            }
            out.push(']');
        }
        Value::Object(m) => {
            // sorted here: serde_json's own order depends on a feature flag
            let sorted: BTreeMap<_, _> = m.iter().collect();
            out.push('{');
            for (i, (k, x)) in sorted.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_string(k, out);
                out.push(':');
                write_canonical(x, out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

fn write_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                for u in c.encode_utf16(&mut [0; 2]) {
                    out.push_str(&format!("\\u{u:04x}"));
                }
            }
        }
    }
    out.push('"');
}

/// Parse `raw`, refusing anything not already in canonical form.
pub fn parse_canonical(raw: &[u8], format: &str) -> Result<Value> {
    let v: Value = serde_json::from_slice(raw).context("not json")?;
    let got = v.get("format").and_then(Value::as_str).unwrap_or("missing");
    ensure!(got == format, "format is {got}, expected {format}");
    ensure!(canonical(&v)? == raw, "not in canonical form");
    Ok(v)
}

#[derive(Debug, Clone, Deserialize)]
pub struct FileRow {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    #[serde(default)]
    pub exec: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub label: String,
    pub platform: String,
    pub files: Vec<FileRow>,
}

impl Manifest {
    pub fn parse(raw: &[u8]) -> Result<Self> {
        let m: Manifest = serde_json::from_value(parse_canonical(raw, FORMAT)?)?;
        ensure!(!m.files.is_empty(), "lists no files");
        for f in &m.files {
            check_path(&f.path)?;
            ensure!(
                f.path != MANIFEST && f.path != MANIFEST_SIG,
                "lists {}, which never lists itself",
                f.path
            );
        }
        ensure!(
            m.files.windows(2).all(|w| w[0].path < w[1].path),
            "files are not in order"
        );
        Ok(m)
    }

    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

/// A path that stays inside the folder it is joined to: relative, posix,
/// and plain names all the way down.
pub fn check_path(p: &str) -> Result<()> {
    let plain = !p.contains(['\\', '\0'])
        && !(cfg!(windows) && p.contains(':'))
        && p.split('/').all(|c| !matches!(c, "" | "." | ".."));
    ensure!(plain, "{p:?} is not a plain path inside the bundle");
    Ok(())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(Sha256::digest(bytes).as_slice())
}

pub fn hex(bytes: &[u8]) -> String {
    sockcore::pass::to_hex(bytes)
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0; 1 << 16];
    loop {
        match f.read(&mut buf)? {
            0 => return Ok(hex(h.finalize().as_slice())),
            n => h.update(&buf[..n]),
        }
    }
}

struct Found {
    size: u64,
    exec: Option<bool>,
}

/// Every file under `dir`, as posix paths relative to the top.
fn walk(dir: &Path, prefix: &str, out: &mut BTreeMap<String, Found>) -> Result<()> {
    for e in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let e = e?;
        let name = e.file_name();
        let name = name
            .to_str()
            .ok_or_else(|| anyhow!("{} is not a utf-8 name", e.path().display()))?;
        let rel = format!("{prefix}{name}");
        let md = e.path().symlink_metadata()?;
        if md.is_dir() {
            walk(&e.path(), &format!("{rel}/"), out)?;
        } else if md.is_file() {
            if rel == MANIFEST || rel == MANIFEST_SIG {
                continue;
            }
            let size = md.len();
            let exec = exec_bit(&md);
            out.insert(rel, Found { size, exec });
        } else {
            bail!("{rel} is not a plain file");
        }
    }
    Ok(())
}

#[cfg(unix)]
fn exec_bit(md: &std::fs::Metadata) -> Option<bool> {
    use std::os::unix::fs::PermissionsExt;
    Some(md.permissions().mode() & 0o111 != 0)
}

/// Windows has no such bit, so there is nothing to compare.
#[cfg(not(unix))]
fn exec_bit(_: &std::fs::Metadata) -> Option<bool> {
    None
}

/// What `dossier.py check` does: every listed file there with its size,
/// hash and exec bit, and nothing unlisted. Names each difference.
pub fn check_tree(dir: &Path, m: &Manifest) -> Result<()> {
    let mut have = BTreeMap::new();
    walk(dir, "", &mut have)?;
    let mut bad = Vec::new();
    for want in &m.files {
        let p = &want.path;
        let Some(got) = have.remove(p) else {
            bad.push(format!("missing  {p}"));
            continue;
        };
        if got.size != want.size || sha256_file(&dir.join(p))? != want.sha256 {
            bad.push(format!("changed  {p}"));
        } else if got.exec.is_some_and(|x| x != want.exec) {
            bad.push(format!("mode     {p}"));
        }
    }
    bad.extend(have.keys().map(|p| format!("extra    {p}")));
    ensure!(
        bad.is_empty(),
        "does not match its manifest:\n  {}",
        bad.join("\n  ")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made by fojo's `dossier.py manifest` and `sign` (openssl) over a
    /// folder with an accented name, so both ends agree on the bytes.
    const RAW: &str = include_str!("../../tests/dossier/manifest.json");
    const SIG: &str = include_str!("../../tests/dossier/manifest.sig");
    const PUB: &str = include_str!("../../tests/dossier/pub.hex");
    const ID: &str = include_str!("../../tests/dossier/id");

    #[test]
    fn reads_what_dossier_py_wrote() {
        let m = Manifest::parse(RAW.as_bytes()).unwrap();
        assert_eq!(sha256_hex(RAW.as_bytes()), ID.trim());
        assert!(m.files.iter().any(|f| f.path == "data/é😀.txt"));
        assert!(m.files.iter().any(|f| f.path == "pd.x86_64" && f.exec));

        let key = key_from_hex(PUB.trim()).unwrap().unwrap();
        verify(RAW.as_bytes(), SIG.as_bytes(), &key).unwrap();
        assert!(verify(&RAW.as_bytes()[1..], SIG.as_bytes(), &key).is_err());
        assert!(verify(RAW.as_bytes(), b"AAAA", &key).is_err());
    }

    #[test]
    fn only_the_canonical_form() {
        let same_json = RAW.replacen(':', ": ", 1);
        for raw in [same_json.as_str(), RAW.trim_end()] {
            let e = Manifest::parse(raw.as_bytes()).unwrap_err().to_string();
            assert!(e.contains("canonical"), "{e}");
        }
        assert!(Manifest::parse(RAW.replace("dossier/1", "dossier/2").as_bytes()).is_err());
        let v = serde_json::json!({"b": "\u{7f}\u{1}\n\"\\é😀", "a": [1, true, null]});
        assert_eq!(
            String::from_utf8(canonical(&v).unwrap()).unwrap(),
            "{\"a\":[1,true,null],\"b\":\"\\u007f\\u0001\\n\\\"\\\\\\u00e9\\ud83d\\ude00\"}\n"
        );
    }

    #[test]
    fn paths_stay_inside() {
        for ok in ["pd", "data/x", "a..b/.c"] {
            check_path(ok).unwrap();
        }
        for no in ["", "/x", "../x", "a/../x", "a//x", "./x", "a/", "a\\x"] {
            assert!(check_path(no).is_err(), "{no}");
        }
    }

    #[test]
    fn baked_keys_parse() {
        Keys::baked().unwrap();
    }
}
