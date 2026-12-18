//! A standing file: principals a game should treat as standing (for pd,
//! its standing captains, `Captain.StandingFile` in pd.ini).
//!
//! One principal per line, `#` comments, blank lines ignored. The services
//! own it and the game only reads it. pd reads the union of this and its
//! own `Captain.Standing` ini list, and reloads on an intercom nudge or an
//! mtime change.
//!
//! Writes are atomic: a temp file in the same directory, then rename, so a
//! game never reads a half-written list.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;

use crate::principal::Principal;

/// Render the file contents. Entries are sorted and deduplicated so the
/// bytes are stable across runs, which keeps the mtime from churning when
/// nothing changed.
pub fn render(entries: &[Principal]) -> String {
    let set: BTreeSet<String> = entries
        .iter()
        .filter(|p| p.allowed_standing())
        .map(|p| p.to_string())
        .collect();
    let mut out = String::from(
        "# standing captains, written by the fojo sidecar. do not edit; edit servers.json\n",
    );
    for e in set {
        out.push_str(&e);
        out.push('\n');
    }
    out
}

/// Parse a standing file. Unknown or `uuid:` lines are returned separately
/// so the caller can log them the way pd would.
pub fn parse(text: &str) -> (Vec<Principal>, Vec<String>) {
    let mut ok = Vec::new();
    let mut bad = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match line.parse::<Principal>() {
            Ok(p) if p.allowed_standing() => ok.push(p),
            _ => bad.push(line.to_string()),
        }
    }
    (ok, bad)
}

/// Write the file only if its contents would change. Returns whether a
/// write happened, so the caller knows whether to nudge pd.
pub fn write_if_changed(path: &Path, entries: &[Principal]) -> std::io::Result<bool> {
    let new = render(entries);
    if let Ok(old) = std::fs::read_to_string(path) {
        if old == new {
            return Ok(false);
        }
    }
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("standing"),
        std::process::id()
    ));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(new.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_is_sorted_and_deduped_and_drops_uuid() {
        let e = vec![
            Principal::Pk("B".into()),
            Principal::Account("did:plc:a".into()),
            Principal::Pk("B".into()),
            Principal::Uuid("x".into()),
        ];
        let r = render(&e);
        let lines: Vec<&str> = r.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(lines, vec!["account:did:plc:a", "pk:B"]);
    }

    #[test]
    fn parse_separates_bad_lines() {
        let (ok, bad) = parse("# c\naccount:did:plc:a\n\nuuid:1\nkey:zz\npk:Q\n");
        assert_eq!(ok.len(), 2);
        assert_eq!(bad, vec!["uuid:1", "key:zz"]);
    }

    #[test]
    fn write_if_changed_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sub").join("standing.list");
        let e = vec![Principal::Account("did:plc:a".into())];
        assert!(write_if_changed(&p, &e).unwrap());
        assert!(!write_if_changed(&p, &e).unwrap());
        let (ok, bad) = parse(&std::fs::read_to_string(&p).unwrap());
        assert_eq!(ok, e);
        assert!(bad.is_empty());
        assert!(write_if_changed(&p, &[]).unwrap());
    }
}
