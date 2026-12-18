//! The diary: pd's server log (`pd.log`, rotated to `pd.log.<UTC>Z`, kept
//! forever — fojo-net `3cfef060d`), and the `CAPTAIN …` lines the captain
//! system writes to it.
//!
//! Line shape (from *The Crew Picks a Captain*):
//!
//! ```text
//! CAPTAIN elected   uuid=… name=… yes=3 no=1 of=5
//! CAPTAIN displaced uuid=… by=standing uuid=…
//! CAPTAIN kick      by=… target=… reason=captain
//! CAPTAIN none      by=console
//! ```
//!
//! The sidecar only needs the verb and the `k=v` fields. Everything else
//! in the log is ignored.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptainLine {
    pub verb: String,
    pub fields: BTreeMap<String, String>,
}

impl CaptainLine {
    pub fn get(&self, k: &str) -> Option<&str> {
        self.fields.get(k).map(String::as_str)
    }
}

/// Parse one log line. Returns `None` for anything that is not a CAPTAIN
/// line. Tolerates a timestamp or log-level prefix before `CAPTAIN`.
pub fn parse_line(line: &str) -> Option<CaptainLine> {
    let idx = line.find("CAPTAIN ")?;
    // guard against a chat message that merely contains the word
    let before = &line[..idx];
    if before.chars().any(|c| c.is_alphabetic()) && !before.trim_end().ends_with(':') {
        return None;
    }
    let rest = line[idx + "CAPTAIN ".len()..].trim();
    let mut it = rest.split_whitespace();
    let verb = it.next()?.to_string();
    let mut fields = BTreeMap::new();
    for tok in it {
        if let Some((k, v)) = tok.split_once('=') {
            fields.insert(k.to_string(), v.to_string());
        }
    }
    Some(CaptainLine { verb, fields })
}

/// Follows `pd.log` in a directory across rotations.
///
/// Rotation renames `pd.log` to `pd.log.<ts>Z` and starts a fresh
/// `pd.log`, so the tailer tracks inode-ish identity by (len shrinks or
/// file missing) and reopens. Good enough for a once-a-second poll.
pub struct Tailer {
    path: PathBuf,
    pos: u64,
    partial: String,
}

impl Tailer {
    /// Start at the end of the current file (skip history) or at the
    /// beginning (replay it).
    pub fn new(log_dir: &Path, from_end: bool) -> Self {
        let path = log_dir.join("pd.log");
        let pos = if from_end {
            std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0)
        } else {
            0
        };
        Self {
            path,
            pos,
            partial: String::new(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Read any new complete lines since the last call.
    pub fn poll(&mut self) -> std::io::Result<Vec<String>> {
        let mut out = Vec::new();
        let meta = match std::fs::metadata(&self.path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(e),
        };
        if meta.len() < self.pos {
            // rotated: the new pd.log is shorter than where we were
            self.pos = 0;
            self.partial.clear();
        }
        if meta.len() == self.pos {
            return Ok(out);
        }
        let mut f = std::fs::File::open(&self.path)?;
        f.seek(SeekFrom::Start(self.pos))?;
        let mut r = BufReader::new(f);
        let mut buf = String::new();
        loop {
            buf.clear();
            let n = r.read_line(&mut buf)?;
            if n == 0 {
                break;
            }
            self.pos += n as u64;
            if buf.ends_with('\n') {
                let mut line = std::mem::take(&mut self.partial);
                line.push_str(buf.trim_end_matches(['\n', '\r']));
                out.push(line);
            } else {
                self.partial.push_str(&buf);
            }
        }
        Ok(out)
    }

    /// Convenience: new CAPTAIN lines only.
    pub fn poll_captain(&mut self) -> std::io::Result<Vec<CaptainLine>> {
        Ok(self.poll()?.iter().filter_map(|l| parse_line(l)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn parses_captain_lines() {
        let l = parse_line("CAPTAIN elected   uuid=018f name=myles yes=3 no=1 of=5").unwrap();
        assert_eq!(l.verb, "elected");
        assert_eq!(l.get("yes"), Some("3"));
        assert_eq!(l.get("name"), Some("myles"));
        let l = parse_line("[12:00:01] NOTE: CAPTAIN none by=console").unwrap();
        assert_eq!(l.verb, "none");
        assert!(parse_line("chat: someone said CAPTAIN hook was great").is_none());
        assert!(parse_line("NET: client 3 joined").is_none());
    }

    #[test]
    fn tails_across_rotation() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("pd.log");
        std::fs::write(&p, "old line\n").unwrap();
        let mut t = Tailer::new(dir.path(), true);
        assert!(t.poll().unwrap().is_empty());
        {
            let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
            write!(f, "CAPTAIN elected uuid=a\npart").unwrap();
        }
        let got = t.poll_captain().unwrap();
        assert_eq!(got.len(), 1);
        {
            let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
            writeln!(f, "ial line").unwrap();
        }
        assert_eq!(t.poll().unwrap(), vec!["partial line"]);
        // rotate
        std::fs::rename(&p, dir.path().join("pd.log.20261028-000000Z")).unwrap();
        std::fs::write(&p, "CAPTAIN none by=console\n").unwrap();
        let got = t.poll_captain().unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].verb, "none");
    }
}
