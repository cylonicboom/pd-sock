//! Unpacking a release archive. A bundle is plain files in plain folders,
//! so anything else in the archive is a refusal, and nothing is ever
//! written outside the folder it is unpacked into.

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, ensure, Context, Result};

use super::dossier::{self, MANIFEST};

/// The three forms fojo's `tools/ci/bundle.sh` packs a release in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    TarGz,
    TarXz,
    Zip,
}

impl Kind {
    pub fn of(name: &str) -> Result<Self> {
        [
            (".tar.gz", Kind::TarGz),
            (".tar.xz", Kind::TarXz),
            (".zip", Kind::Zip),
        ]
        .into_iter()
        .find(|(ext, _)| name.ends_with(ext))
        .map(|(_, k)| k)
        .ok_or_else(|| anyhow!("{name:?} is not a .tar.gz, .tar.xz or .zip"))
    }
}

/// Unpack `archive` into `dest`, a folder that is there and empty.
pub fn unpack(archive: &Path, kind: Kind, dest: &Path) -> Result<()> {
    let file = BufReader::new(File::open(archive)?);
    match kind {
        Kind::TarGz => untar(flate2::bufread::MultiGzDecoder::new(file), dest),
        Kind::TarXz => {
            // the decoder only pushes, so the tar lands beside the archive first
            let plain = archive.with_extension("tar");
            let mut out = BufWriter::new(File::create(&plain)?);
            let mut file = file;
            lzma_rs::xz_decompress(&mut file, &mut out)
                .map_err(|e| anyhow!("the archive does not decompress: {e:?}"))?;
            out.flush()?;
            untar(BufReader::new(File::open(&plain)?), dest)
        }
        Kind::Zip => unzip(file, dest),
    }
}

fn untar(r: impl Read, dest: &Path) -> Result<()> {
    for e in tar::Archive::new(r).entries()? {
        let mut e = e?;
        let name = String::from_utf8(e.path_bytes().into_owned())
            .map_err(|_| anyhow!("the archive has a name that is not utf-8"))?;
        let kind = e.header().entry_type();
        ensure!(
            kind.is_file() || kind.is_dir(),
            "the archive holds {name:?}, which is not a plain file or folder"
        );
        let exec = e.header().mode()? & 0o111 != 0;
        put(dest, &name, kind.is_dir(), exec, &mut e)?;
    }
    Ok(())
}

fn unzip(file: BufReader<File>, dest: &Path) -> Result<()> {
    let mut z = zip::ZipArchive::new(file)?;
    for i in 0..z.len() {
        let mut e = z.by_index(i)?;
        let name = e.name()?.into_owned();
        let mode = e.unix_mode().unwrap_or(0);
        ensure!(
            matches!(mode & 0o170000, 0 | 0o100000 | 0o040000) && !e.is_symlink(),
            "the archive holds {name:?}, which is not a plain file or folder"
        );
        let is_dir = e.is_dir();
        put(dest, &name, is_dir, mode & 0o111 != 0, &mut e)?;
    }
    Ok(())
}

fn put(dest: &Path, name: &str, is_dir: bool, exec: bool, body: &mut impl Read) -> Result<()> {
    let rel = if is_dir {
        name.strip_suffix('/').unwrap_or(name)
    } else {
        name
    };
    dossier::check_path(rel).context("the archive")?;
    let path = dest.join(rel);
    if is_dir {
        return std::fs::create_dir_all(&path).with_context(|| format!("unpacking {name:?}"));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("unpacking {name:?}"))?;
    }
    let mut opts = std::fs::OpenOptions::new();
    // never over a file already there: one name, or one name in two cases
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(if exec { 0o755 } else { 0o644 });
    }
    #[cfg(not(unix))]
    let _ = exec;
    let mut f = opts
        .open(&path)
        .with_context(|| format!("unpacking {name:?}"))?;
    std::io::copy(body, &mut f).with_context(|| format!("unpacking {name:?}"))?;
    Ok(())
}

/// Where the bundle starts: the top, or the one folder `bundle.sh` wraps a
/// release in.
pub fn bundle_root(dir: &Path) -> Result<PathBuf> {
    if dir.join(MANIFEST).is_file() {
        return Ok(dir.to_path_buf());
    }
    let top: Vec<_> = std::fs::read_dir(dir)?.collect::<std::io::Result<_>>()?;
    match top.as_slice() {
        [only] if only.path().join(MANIFEST).is_file() => Ok(only.path()),
        _ => Err(anyhow!("the archive has no {MANIFEST} at its top")),
    }
}
