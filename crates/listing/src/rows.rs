//! Rows: directory entries turned into what a browser draws.
//!
//! A row has two independent marks, the same two pd's own browser uses:
//!
//! - **liveness**: `answering` or `silent`. Here it comes from the heartbeat
//!   on the entry, because a web page cannot ping a game server. pd's own
//!   browsers ping and do not need this.
//! - **stale**: the listing has shown no sign of being kept up for longer
//!   than the stale window. An absent time is never stale; a window of 0
//!   turns the mark off.
//!
//! Silent and stale rows are hidden unless the filter asks for them.
//!
//! A third mark says which build the server runs and who vouches for it:
//!
//! - **signing**: `stable`, `test` or `unsigned`. A row is signed when its
//!   bundle id is listed in a channel's release index. This crate holds no
//!   key and fetches nothing: the caller checks each index's signature
//!   against the key it pins and passes in the ids ([`SignedIds`]). The
//!   entry's own `channel` is what the server said of itself and decides
//!   nothing here; it is carried on the row as a hint.
//!
//! Every build is shown unless the filter narrows it: an unsigned row is
//! marked, not hidden.
//!
//! Nothing here reads a clock: the caller passes `now`.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::servers::{ServerEntry, ServersFile};

/// How old things may get before a row changes state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Windows {
    /// A beat older than this is silence. Two missed five-minute beats.
    pub silent_after_secs: i64,
    /// A listing untouched for longer than this is stale. 0 = never.
    pub stale_after_hours: i64,
    /// How far ahead of `now` a beat may claim to be and still count. A
    /// beat dated further ahead than this is treated as silence, so a
    /// record cannot look alive forever by lying about the time.
    pub skew_secs: i64,
}

impl Default for Windows {
    fn default() -> Self {
        Self {
            silent_after_secs: 600,
            stale_after_hours: 168,
            skew_secs: 120,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Liveness {
    Answering,
    Silent,
}

/// Who vouches for the build a row runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Signing {
    /// Its bundle id is in the stable index.
    Stable,
    /// Its bundle id is in the test index and not the stable one.
    Test,
    /// It names no bundle id, or one no index the viewer trusts lists.
    Unsigned,
}

/// The bundle ids each channel's release index lists. The caller fills
/// this only from an index whose signature it checked against the key it
/// pins for that channel; an index it could not fetch or verify adds
/// nothing. Empty (the default) means nothing reads as signed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignedIds {
    pub stable: BTreeSet<String>,
    pub test: BTreeSet<String>,
}

impl SignedIds {
    /// Who vouches for bundle `build`. Stable wins when both list it: a
    /// promoted build keeps its id.
    pub fn signing(&self, build: Option<&str>) -> Signing {
        match build {
            Some(id) if self.stable.contains(id) => Signing::Stable,
            Some(id) if self.test.contains(id) => Signing::Test,
            _ => Signing::Unsigned,
        }
    }
}

/// Which builds the viewer chose to see.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Builds {
    /// Every row; an unsigned one is marked, not hidden.
    #[default]
    Any,
    /// Stable and test: anything a pinned key vouches for.
    Signed,
    /// Stable only.
    Stable,
}

impl Builds {
    pub fn lets(self, s: Signing) -> bool {
        match self {
            Builds::Any => true,
            Builds::Signed => s != Signing::Unsigned,
            Builds::Stable => s == Signing::Stable,
        }
    }
}

/// Who is looking, when that is known: the helper knows which client it
/// ships with, a web page does not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Viewer {
    pub game: String,
    pub client: String,
    /// The viewer's own protocol version; 0 = unknown, not compared.
    pub proto: u32,
}

/// One row, ready to draw or to print as JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    /// The server's name as listed. With `did` it identifies the server,
    /// so it is never altered; draw `display_name` instead.
    pub name: String,
    /// `name` with control characters turned to spaces and cut to 64
    /// characters. Still untrusted text: show it as text, never as markup.
    pub display_name: String,
    pub host: String,
    pub port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    pub proto: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub did: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub beat_at: Option<DateTime<Utc>>,
    pub liveness: Liveness,
    /// Seconds since the last beat, when there is one. Never negative.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seen_secs_ago: Option<i64>,
    pub stale: bool,
    /// The release bundle id the server says it runs, when it says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    /// Tag or commit, for people.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build_label: Option<String>,
    /// The channel the server claims. A hint to show beside `signing`,
    /// never a reason to call a row signed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    pub signing: Signing,
    /// Why this viewer could not join, in words; absent when it could, or
    /// when nobody said who is looking.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why_not: Option<String>,
}

/// What the viewer chose to see. All off / empty is the default view. A
/// face keeps this between runs (ruled 2026-12-03); it reads back from
/// partial JSON, so a file saved before a field existed still loads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filter {
    pub show_silent: bool,
    pub show_stale: bool,
    /// Only this game, when set.
    pub game: Option<String>,
    /// Only this client, when set.
    pub client: Option<String>,
    /// Which builds: any (the default), signed, or stable only.
    pub builds: Builds,
}

/// The rows of a directory file, in file order, and how many entries were
/// left out because their host is not something to hand to a resolver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Listing {
    pub rows: Vec<Row>,
    pub skipped: usize,
}

pub fn liveness(e: &ServerEntry, now: DateTime<Utc>, w: &Windows) -> Liveness {
    let Some(at) = e.beat_at else {
        return Liveness::Silent;
    };
    if e.beat_state.as_deref().is_some_and(|s| s != "up") {
        return Liveness::Silent;
    }
    let age = (now - at).num_seconds();
    if age < -w.skew_secs || age > w.silent_after_secs {
        return Liveness::Silent;
    }
    Liveness::Answering
}

/// The newest sign that someone keeps this listing up: the record's own
/// time, or a beat. A beat dated ahead of `now` beyond the skew is ignored.
fn last_sign(e: &ServerEntry, now: DateTime<Utc>, w: &Windows) -> Option<DateTime<Utc>> {
    let beat = e
        .beat_at
        .filter(|at| (now - *at).num_seconds() >= -w.skew_secs);
    match (e.updated_at, beat) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

pub fn is_stale(e: &ServerEntry, now: DateTime<Utc>, w: &Windows) -> bool {
    if w.stale_after_hours <= 0 {
        return false;
    }
    match last_sign(e, now, w) {
        Some(t) => (now - t).num_seconds() > w.stale_after_hours * 3600,
        None => false,
    }
}

/// Why `v` could not join `e`. An entry that names no game or client is
/// taken to be the viewer's own kind, as an operator's hand-kept file is.
/// Versions are compared only within one client, and only when both sides
/// state one.
pub fn why_not(e: &ServerEntry, v: &Viewer) -> Option<String> {
    let game = e.game.as_deref().unwrap_or(&v.game);
    let client = e.client.as_deref().unwrap_or(&v.client);
    if game != v.game || client != v.client {
        return Some(format!(
            "a {game} server running {client}, this is {}",
            v.client
        ));
    }
    if e.proto != 0 && v.proto != 0 && e.proto != v.proto {
        return Some(format!(
            "it runs version {}, this is version {}",
            e.proto, v.proto
        ));
    }
    None
}

/// A host is letters, digits and `. _ : % - [ ]`, the set pd's own list
/// reader accepts. Anything else is not handed on.
pub fn host_ok(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:%-[]".contains(&b))
}

pub fn display_name(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(64)
        .collect::<String>()
        .trim()
        .to_string()
}

pub fn row(
    e: &ServerEntry,
    now: DateTime<Utc>,
    w: &Windows,
    viewer: Option<&Viewer>,
    signed: &SignedIds,
) -> Row {
    Row {
        name: e.name.clone(),
        display_name: display_name(&e.name),
        host: e.host.clone(),
        port: e.port,
        game: e.game.clone(),
        client: e.client.clone(),
        proto: e.proto,
        did: e.did.clone(),
        uri: e.uri.clone(),
        updated_at: e.updated_at,
        beat_at: e.beat_at,
        liveness: liveness(e, now, w),
        seen_secs_ago: e.beat_at.map(|at| (now - at).num_seconds().max(0)),
        stale: is_stale(e, now, w),
        build: e.build.clone(),
        build_label: e.build_label.clone(),
        channel: e.channel.clone(),
        signing: signed.signing(e.build.as_deref()),
        why_not: viewer.and_then(|v| why_not(e, v)),
    }
}

pub fn listing(
    file: &ServersFile,
    now: DateTime<Utc>,
    w: &Windows,
    viewer: Option<&Viewer>,
    signed: &SignedIds,
) -> Listing {
    let mut rows = Vec::with_capacity(file.servers.len());
    let mut skipped = 0;
    for e in &file.servers {
        if host_ok(&e.host) {
            rows.push(row(e, now, w, viewer, signed));
        } else {
            skipped += 1;
        }
    }
    Listing { rows, skipped }
}

/// Whether the filter lets this row be seen.
pub fn shown(r: &Row, f: &Filter) -> bool {
    if r.liveness == Liveness::Silent && !f.show_silent {
        return false;
    }
    if r.stale && !f.show_stale {
        return false;
    }
    if !f.builds.lets(r.signing) {
        return false;
    }
    if f.game
        .as_deref()
        .is_some_and(|g| r.game.as_deref() != Some(g))
    {
        return false;
    }
    if f.client
        .as_deref()
        .is_some_and(|c| r.client.as_deref() != Some(c))
    {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    const NOW: &str = "2026-12-07T12:00:00Z";

    fn entry(json: &str) -> ServerEntry {
        serde_json::from_str(json).unwrap()
    }

    fn with_beat(at: &str, state: Option<&str>) -> ServerEntry {
        let mut e = entry(r#"{"name":"a","host":"h"}"#);
        e.beat_at = Some(t(at));
        e.beat_state = state.map(str::to_string);
        e
    }

    #[test]
    fn no_beat_is_silent() {
        let e = entry(r#"{"name":"a","host":"h"}"#);
        assert_eq!(liveness(&e, t(NOW), &Windows::default()), Liveness::Silent);
    }

    #[test]
    fn a_beat_counts_for_ten_minutes() {
        let w = Windows::default();
        let live = |at| liveness(&with_beat(at, Some("up")), t(NOW), &w);
        assert_eq!(live("2026-12-07T11:57:00Z"), Liveness::Answering);
        assert_eq!(live("2026-12-07T11:50:00Z"), Liveness::Answering);
        assert_eq!(live("2026-12-07T11:49:59Z"), Liveness::Silent);
    }

    #[test]
    fn a_beat_with_no_state_counts_as_up() {
        let e = with_beat("2026-12-07T11:59:00Z", None);
        assert_eq!(
            liveness(&e, t(NOW), &Windows::default()),
            Liveness::Answering
        );
    }

    #[test]
    fn a_down_beat_is_silent_at_once() {
        for state in ["down", "UP", "", "maintenance"] {
            let e = with_beat("2026-12-07T11:59:59Z", Some(state));
            assert_eq!(
                liveness(&e, t(NOW), &Windows::default()),
                Liveness::Silent,
                "{state:?}"
            );
        }
    }

    #[test]
    fn a_beat_from_the_future_does_not_count() {
        let w = Windows::default();
        let live = |at| liveness(&with_beat(at, Some("up")), t(NOW), &w);
        // a little clock skew is let through
        assert_eq!(live("2026-12-07T12:02:00Z"), Liveness::Answering);
        assert_eq!(live("2026-12-07T12:02:01Z"), Liveness::Silent);
        assert_eq!(live("2099-01-01T00:00:00Z"), Liveness::Silent);
        // and it is never reported as seen a negative time ago
        let r = row(
            &with_beat("2026-12-07T12:01:00Z", Some("up")),
            t(NOW),
            &w,
            None,
            &SignedIds::default(),
        );
        assert_eq!(r.seen_secs_ago, Some(0));
    }

    #[test]
    fn stale_is_a_week_and_an_absent_time_is_never_stale() {
        let w = Windows::default();
        let stale = |json| is_stale(&entry(json), t(NOW), &w);
        assert!(!stale(r#"{"name":"a","host":"h"}"#));
        assert!(!stale(
            r#"{"name":"a","host":"h","updated_at":"2026-11-30T12:00:00Z"}"#
        ));
        assert!(stale(
            r#"{"name":"a","host":"h","updated_at":"2026-11-30T11:59:59Z"}"#
        ));
        // a time ahead of now is not stale
        assert!(!stale(
            r#"{"name":"a","host":"h","updated_at":"2027-01-01T00:00:00Z"}"#
        ));
    }

    #[test]
    fn a_stale_window_of_zero_turns_stale_off() {
        let w = Windows {
            stale_after_hours: 0,
            ..Windows::default()
        };
        let e = entry(r#"{"name":"a","host":"h","updated_at":"2020-01-01T00:00:00Z"}"#);
        assert!(!is_stale(&e, t(NOW), &w));
    }

    #[test]
    fn a_beat_keeps_an_old_record_from_going_stale() {
        let w = Windows::default();
        let mut e = entry(r#"{"name":"a","host":"h","updated_at":"2026-09-01T00:00:00Z"}"#);
        assert!(is_stale(&e, t(NOW), &w));
        e.beat_at = Some(t("2026-12-07T11:58:00Z"));
        assert!(!is_stale(&e, t(NOW), &w));
        // a down beat is still a sign the listing is kept up
        e.beat_state = Some("down".into());
        assert!(!is_stale(&e, t(NOW), &w));
        // a beat from the far future is not
        e.beat_at = Some(t("2099-01-01T00:00:00Z"));
        assert!(is_stale(&e, t(NOW), &w));
    }

    fn fojo() -> Viewer {
        Viewer {
            game: "pd".into(),
            client: "fojo".into(),
            proto: 96,
        }
    }

    #[test]
    fn only_the_same_client_can_join() {
        let v = fojo();
        let why = |json| why_not(&entry(json), &v);
        assert_eq!(
            why(r#"{"name":"a","host":"h","game":"pd","client":"fojo","proto":96}"#),
            None
        );
        assert_eq!(
            why(r#"{"name":"a","host":"h","game":"pd","client":"kai","proto":96}"#).unwrap(),
            "a pd server running kai, this is fojo"
        );
        assert_eq!(
            why(r#"{"name":"a","host":"h","game":"ge","client":"midas"}"#).unwrap(),
            "a ge server running midas, this is fojo"
        );
        // same client name under another game is still another thing
        assert!(why(r#"{"name":"a","host":"h","game":"ge","client":"fojo"}"#).is_some());
    }

    #[test]
    fn an_entry_that_names_no_client_is_the_viewers_own() {
        let v = fojo();
        assert_eq!(why_not(&entry(r#"{"name":"a","host":"h"}"#), &v), None);
        assert_eq!(
            why_not(&entry(r#"{"name":"a","host":"h","game":"pd"}"#), &v),
            None
        );
    }

    #[test]
    fn versions_compare_only_within_a_client_and_only_when_stated() {
        let v = fojo();
        let why = |json| why_not(&entry(json), &v);
        assert_eq!(
            why(r#"{"name":"a","host":"h","client":"fojo","proto":95}"#).unwrap(),
            "it runs version 95, this is version 96"
        );
        assert_eq!(
            why(r#"{"name":"a","host":"h","client":"fojo","proto":0}"#),
            None
        );
        // another client's number is never compared: the client is the reason
        assert!(
            why(r#"{"name":"a","host":"h","game":"pd","client":"kai","proto":95}"#)
                .unwrap()
                .contains("running kai")
        );
        let unknown = Viewer { proto: 0, ..fojo() };
        assert_eq!(
            why_not(&entry(r#"{"name":"a","host":"h","proto":95}"#), &unknown),
            None
        );
    }

    #[test]
    fn nobody_looking_means_no_verdict() {
        let e = entry(r#"{"name":"a","host":"h","game":"ge","client":"midas"}"#);
        let r = row(&e, t(NOW), &Windows::default(), None, &SignedIds::default());
        assert_eq!(r.why_not, None);
    }

    #[test]
    fn hosts_that_are_not_hosts_are_left_out() {
        for ok in [
            "baeddel.institute",
            "100.64.0.2",
            "[fe80::1%en0]",
            "lobby_1.lan",
            "h",
        ] {
            assert!(host_ok(ok), "{ok}");
        }
        let long = "a".repeat(254);
        for bad in [
            "",
            "a b",
            "h/path",
            "h?x=1",
            "<script>",
            "h\n",
            "h;rm",
            long.as_str(),
        ] {
            assert!(!host_ok(bad), "{bad:?}");
        }
        let f = ServersFile::parse(
            r#"{"servers":[{"name":"ok","host":"h"},{"name":"bad","host":"h/x"},{"name":"ok2","host":"i"}]}"#,
        )
        .unwrap();
        let l = listing(&f, t(NOW), &Windows::default(), None, &SignedIds::default());
        assert_eq!(l.skipped, 1);
        let names: Vec<_> = l.rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["ok", "ok2"]);
    }

    #[test]
    fn a_name_is_cleaned_for_display_and_kept_whole_as_the_key() {
        let e = entry(r#"{"name":"a\u0007b\nc","host":"h"}"#);
        let r = row(&e, t(NOW), &Windows::default(), None, &SignedIds::default());
        assert_eq!(r.name, "a\u{7}b\nc");
        assert_eq!(r.display_name, "a b c");
        assert_eq!(display_name(&"x".repeat(200)).chars().count(), 64);
        // markup is not this crate's to strip: it stays, and is drawn as text
        assert_eq!(display_name("<b>hi</b>"), "<b>hi</b>");
    }

    fn sample() -> Listing {
        let f = ServersFile::parse(
            r#"{"servers":[
            {"name":"up","host":"h","game":"pd","client":"fojo","beat_at":"2026-12-07T11:58:00Z","beat_state":"up"},
            {"name":"quiet","host":"h","game":"pd","client":"fojo","updated_at":"2026-12-06T00:00:00Z"},
            {"name":"old","host":"h","game":"pd","client":"kai","updated_at":"2026-01-01T00:00:00Z"},
            {"name":"ge","host":"h","game":"ge","client":"midas","beat_at":"2026-12-07T11:59:00Z"}
            ]}"#,
        )
        .unwrap();
        listing(&f, t(NOW), &Windows::default(), None, &SignedIds::default())
    }

    fn names(l: &Listing, f: &Filter) -> Vec<String> {
        l.rows
            .iter()
            .filter(|r| shown(r, f))
            .map(|r| r.name.clone())
            .collect()
    }

    #[test]
    fn the_default_view_hides_silent_and_stale() {
        let l = sample();
        assert_eq!(names(&l, &Filter::default()), ["up", "ge"]);
    }

    #[test]
    fn each_toggle_shows_its_own_kind() {
        let l = sample();
        let silent = Filter {
            show_silent: true,
            ..Filter::default()
        };
        // "old" is silent and stale: it needs both toggles
        assert_eq!(names(&l, &silent), ["up", "quiet", "ge"]);
        let both = Filter {
            show_silent: true,
            show_stale: true,
            ..Filter::default()
        };
        assert_eq!(names(&l, &both), ["up", "quiet", "old", "ge"]);
        let stale_only = Filter {
            show_stale: true,
            ..Filter::default()
        };
        assert_eq!(names(&l, &stale_only), ["up", "ge"]);
    }

    #[test]
    fn game_and_client_narrow_the_view() {
        let l = sample();
        let all = Filter {
            show_silent: true,
            show_stale: true,
            ..Filter::default()
        };
        let pd = Filter {
            game: Some("pd".into()),
            ..all.clone()
        };
        assert_eq!(names(&l, &pd), ["up", "quiet", "old"]);
        let kai = Filter {
            client: Some("kai".into()),
            ..all
        };
        assert_eq!(names(&l, &kai), ["old"]);
        // a row that names no game does not match a game filter
        let bare = row(
            &with_beat("2026-12-07T11:59:00Z", None),
            t(NOW),
            &Windows::default(),
            None,
            &SignedIds::default(),
        );
        assert!(shown(&bare, &Filter::default()));
        assert!(!shown(&bare, &pd));
    }

    #[test]
    fn a_filter_reads_back_from_partial_json() {
        let f: Filter = serde_json::from_str(r#"{"show_silent":true}"#).unwrap();
        assert!(f.show_silent && !f.show_stale && f.game.is_none());
        let f: Filter = serde_json::from_str("{}").unwrap();
        assert_eq!(f, Filter::default());
        // a file saved before the build filter existed shows every build
        assert_eq!(f.builds, Builds::Any);
        for (json, want) in [
            (r#"{"builds":"any"}"#, Builds::Any),
            (r#"{"builds":"signed"}"#, Builds::Signed),
            (r#"{"builds":"stable","show_stale":true}"#, Builds::Stable),
        ] {
            let f: Filter = serde_json::from_str(json).unwrap();
            assert_eq!(f.builds, want, "{json}");
            // and what is saved reads back the same
            let again: Filter = serde_json::from_str(&serde_json::to_string(&f).unwrap()).unwrap();
            assert_eq!(again, f);
        }
        assert_eq!(
            serde_json::to_string(&Filter::default()).unwrap(),
            r#"{"show_silent":false,"show_stale":false,"game":null,"client":null,"builds":"any"}"#
        );
        // a word this build does not know is refused, not guessed at: the
        // face falls back to its defaults
        assert!(serde_json::from_str::<Filter>(r#"{"builds":"nightly"}"#).is_err());
    }

    const B1: &str = "93ef275f90bb97927e040a61213fcc12e647cc00e66a62939252050f86454b8c";
    const B2: &str = "0000000000000000000000000000000000000000000000000000000000000abc";
    const B3: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    fn ids(stable: &[&str], test: &[&str]) -> SignedIds {
        SignedIds {
            stable: stable.iter().map(|s| s.to_string()).collect(),
            test: test.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn a_row_is_signed_when_an_index_lists_its_build() {
        let signed = ids(&[B1], &[B1, B2]);
        assert_eq!(signed.signing(Some(B1)), Signing::Stable, "stable wins");
        assert_eq!(signed.signing(Some(B2)), Signing::Test);
        assert_eq!(signed.signing(Some(B3)), Signing::Unsigned);
        assert_eq!(signed.signing(None), Signing::Unsigned);
        // no index at all: nothing reads as signed
        assert_eq!(SignedIds::default().signing(Some(B1)), Signing::Unsigned);
    }

    #[test]
    fn the_servers_own_channel_signs_nothing() {
        // the server wrote "stable" itself; no index lists its build
        let e = entry(&format!(
            r#"{{"name":"a","host":"h","build":"{B3}","build_label":"v9","channel":"stable"}}"#
        ));
        let r = row(&e, t(NOW), &Windows::default(), None, &ids(&[B1], &[B2]));
        assert_eq!(r.signing, Signing::Unsigned);
        assert_eq!(r.channel.as_deref(), Some("stable"), "kept as a hint");
        assert_eq!(r.build_label.as_deref(), Some("v9"));
        // and one that says "unpublished" of a listed build is still signed
        let e = entry(&format!(
            r#"{{"name":"a","host":"h","build":"{B1}","channel":"unpublished"}}"#
        ));
        let r = row(&e, t(NOW), &Windows::default(), None, &ids(&[B1], &[]));
        assert_eq!(r.signing, Signing::Stable);
        // a channel with no build id beside it is nothing to look up
        let e = entry(r#"{"name":"a","host":"h","channel":"stable"}"#);
        let r = row(&e, t(NOW), &Windows::default(), None, &ids(&[B1], &[]));
        assert_eq!(r.signing, Signing::Unsigned);
    }

    fn built() -> Listing {
        let beat = r#""beat_at":"2026-12-07T11:58:00Z""#;
        let f = ServersFile::parse(&format!(
            r#"{{"servers":[
            {{"name":"stable","host":"h",{beat},"build":"{B1}"}},
            {{"name":"test","host":"h",{beat},"build":"{B2}"}},
            {{"name":"other","host":"h",{beat},"build":"{B3}","channel":"stable"}},
            {{"name":"dev","host":"h",{beat},"channel":"unpublished"}}
            ]}}"#
        ))
        .unwrap();
        listing(&f, t(NOW), &Windows::default(), None, &ids(&[B1], &[B2]))
    }

    #[test]
    fn the_default_view_shows_every_build() {
        let l = built();
        assert_eq!(
            names(&l, &Filter::default()),
            ["stable", "test", "other", "dev"]
        );
        let marks: Vec<_> = l.rows.iter().map(|r| r.signing).collect();
        assert_eq!(
            marks,
            [
                Signing::Stable,
                Signing::Test,
                Signing::Unsigned,
                Signing::Unsigned
            ]
        );
    }

    #[test]
    fn the_build_filter_narrows_to_signed_or_stable() {
        let l = built();
        let only = |builds| Filter {
            builds,
            ..Filter::default()
        };
        assert_eq!(names(&l, &only(Builds::Signed)), ["stable", "test"]);
        assert_eq!(names(&l, &only(Builds::Stable)), ["stable"]);
        // with no index to go by, a signed-only view is empty
        let f = ServersFile::parse(&format!(
            r#"{{"servers":[{{"name":"a","host":"h","beat_at":"2026-12-07T11:58:00Z","build":"{B1}"}}]}}"#
        ))
        .unwrap();
        let none = listing(&f, t(NOW), &Windows::default(), None, &SignedIds::default());
        assert_eq!(names(&none, &Filter::default()), ["a"]);
        assert!(names(&none, &only(Builds::Signed)).is_empty());
    }

    #[test]
    fn the_row_json_is_this_shape() {
        let f = ServersFile::parse(
            r#"{"servers":[{"name":"lan-team","host":"lobby.fojo.lan","port":27100,"game":"pd","client":"fojo","proto":96,"updated_at":"2026-12-03T20:37:39.273Z","did":"did:plc:y","uri":"at://did:plc:y/institute.baeddel.net.server/lan-team","beat_at":"2026-12-07T11:57:00Z","beat_state":"up"}]}"#,
        )
        .unwrap();
        let l = listing(
            &f,
            t(NOW),
            &Windows::default(),
            Some(&fojo()),
            &SignedIds::default(),
        );
        assert_eq!(
            serde_json::to_string(&l).unwrap(),
            r#"{"rows":[{"name":"lan-team","display_name":"lan-team","host":"lobby.fojo.lan","port":27100,"game":"pd","client":"fojo","proto":96,"did":"did:plc:y","uri":"at://did:plc:y/institute.baeddel.net.server/lan-team","updated_at":"2026-12-03T20:37:39.273Z","beat_at":"2026-12-07T11:57:00Z","liveness":"answering","seen_secs_ago":180,"stale":false,"signing":"unsigned"}],"skipped":0}"#
        );
        // the smallest row: only what is always there
        let f = ServersFile::parse(r#"{"servers":[{"name":"a","host":"h"}]}"#).unwrap();
        let l = listing(&f, t(NOW), &Windows::default(), None, &SignedIds::default());
        assert_eq!(
            serde_json::to_string(&l.rows[0]).unwrap(),
            r#"{"name":"a","display_name":"a","host":"h","port":27100,"proto":0,"liveness":"silent","stale":false,"signing":"unsigned"}"#
        );
        // a row that says its build, on a build the test index lists
        let f = ServersFile::parse(&format!(
            r#"{{"servers":[{{"name":"a","host":"h","build":"{B2}","build_label":"v0.4.0-rc1","channel":"test"}}]}}"#
        ))
        .unwrap();
        let l = listing(&f, t(NOW), &Windows::default(), None, &ids(&[], &[B2]));
        assert_eq!(
            serde_json::to_string(&l.rows[0]).unwrap(),
            format!(
                r#"{{"name":"a","display_name":"a","host":"h","port":27100,"proto":0,"liveness":"silent","stale":false,"build":"{B2}","build_label":"v0.4.0-rc1","channel":"test","signing":"test"}}"#
            )
        );
    }
}
