//! The server list the way fojo-servers and the in-game Servers tab draw it:
//! the entries in servers.json, each asked kai's connectionless summary query
//! (PDQM) over UDP, and fojo's FJ block read from the answer.
//!
//! Byte formats follow fojo `tools/serverbrowser/main.cpp` (parseReply,
//! queryCrc) and `port/src/net/netbrowseinfo.c` (netBrowseInfoRead), block
//! versions 1 and 2 (`port/include/net/netbrowse.h`). IPv4, as both of those.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sockcore::servers::{ServerEntry, ServersFile};
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;

const MAGIC: [u8; 5] = *b"PDQM\x01";
const QUERYTYPE_SUMMARY: u8 = 0;
pub const QF_INPROGRESS: u8 = 1 << 0;
pub const QF_PASSWORD: u8 = 1 << 1;
pub const QF_DEDICATED: u8 = 1 << 2;

pub const F_SIGNIN: u8 = 1 << 0;
pub const F_INHUB: u8 = 1 << 3;

pub const MODE_COMBAT: u8 = 1;
pub const MODE_TEAM: u8 = 2;

pub const SEAT_TAKEN: u8 = 1;
pub const SEAT_BUDDY: u8 = 2;

/// Ask again this often; call a server silent after this many unanswered.
const ASK_EVERY: Duration = Duration::from_secs(3);
const SILENT_AFTER: u32 = 3;

/// What the FJ block says (netbrowseinfo).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Info {
    pub mode: u8,
    pub flags: u8,
    pub difficulty: u8,
    /// (role letter, taken) per seat
    pub seats: Vec<(u8, u8)>,
    pub stage: String,
    pub captain: String,
    /// Version 2: which build. None from a version 1 server.
    pub build: Option<BuildInfo>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildInfo {
    /// The bundle id, 64 hex digits, when a manifest ships beside the server.
    pub id: Option<String>,
    pub label: String,
    /// 0 unpublished, 1 stable, 2 test
    pub channel: u8,
    pub modset: String,
    pub mods: Vec<String>,
}

/// kai's summary and, when there was one, the block.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reply {
    pub proto: u32,
    pub qflags: u8,
    pub players: u8,
    pub maxplayers: u8,
    pub name: String,
    pub info: Option<Info>,
}

/// kai's checksum (netmsg's CRC-16 variant).
fn crc(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        let mut x = (crc >> 8) ^ u16::from(b);
        x ^= x >> 4;
        crc = crc.wrapping_add((crc << 8) ^ (x << 12) ^ (x << 5) ^ x);
    }
    crc
}

pub fn question() -> [u8; 6] {
    let mut q = [0u8; 6];
    q[..5].copy_from_slice(&MAGIC);
    q[5] = QUERYTYPE_SUMMARY;
    q
}

/// A u16-length, NUL-ended string, as kai writes them.
fn kai_str(d: &[u8], end: usize, at: &mut usize) -> Option<String> {
    let len = usize::from(u16::from_le_bytes(d.get(*at..*at + 2)?.try_into().ok()?));
    *at += 2;
    if len == 0 {
        return Some(String::new());
    }
    if *at + len > end || d[*at + len - 1] != 0 {
        return None;
    }
    let s = String::from_utf8_lossy(&d[*at..*at + len - 1]).into_owned();
    *at += len;
    Some(s)
}

/// A u8-length string, as the block writes them.
fn fj_str(d: &[u8], end: usize, at: &mut usize) -> Option<String> {
    if *at >= end {
        return None;
    }
    let n = usize::from(d[*at]);
    *at += 1;
    if *at + n > end {
        return None;
    }
    let s: String = d[*at..*at + n]
        .iter()
        .map(|&c| {
            if c.is_ascii_graphic() || c == b' ' {
                c as char
            } else {
                '?'
            }
        })
        .collect();
    *at += n;
    Some(s)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// netBrowseInfoRead: None when there is no block or it is malformed.
fn read_block(d: &[u8]) -> Option<Info> {
    if d.len() < 5 || &d[..2] != b"FJ" || d[2] < 1 {
        return None;
    }
    let version = d[2];
    let end = 5 + usize::from(u16::from_le_bytes([d[3], d[4]]));
    if end > d.len() {
        return None;
    }
    let mut at = 5;
    if at + 4 > end {
        return None;
    }
    let mut info = Info {
        mode: d[at],
        flags: d[at + 1],
        difficulty: d[at + 2].min(3),
        ..Default::default()
    };
    let seats = usize::from(d[at + 3]);
    at += 4;
    if at + seats * 2 + 7 > end {
        return None;
    }
    for i in 0..seats {
        let (role, taken) = (d[at], d[at + 1]);
        at += 2;
        if i < 8 {
            let role = if matches!(role, b'b' | b'c' | b'a') {
                role
            } else {
                b'?'
            };
            info.seats.push((role, taken.min(SEAT_BUDDY)));
        }
    }
    at += 3 + 4; // captain kind, captains aboard, mods, mod digest
    info.stage = fj_str(d, end, &mut at)?;
    info.captain = fj_str(d, end, &mut at)?;
    if info.mode > MODE_TEAM {
        info.mode = 0;
    }
    if version >= 2 {
        if at + 33 > end {
            return None;
        }
        let has = d[at] != 0;
        let id = has.then(|| hex(&d[at + 1..at + 33]));
        at += 33;
        let label = fj_str(d, end, &mut at)?;
        if at + 2 + 32 > end {
            return None;
        }
        let channel = if d[at] > 2 { 0 } else { d[at] };
        let modset = hex(&d[at + 1..at + 33]);
        at += 33;
        let listed = usize::from(d[at]);
        at += 1;
        let mut mods = Vec::new();
        for i in 0..listed {
            let name = fj_str(d, end, &mut at)?;
            if at + 8 > end {
                return None;
            }
            at += 8;
            if i < 8 {
                mods.push(name);
            }
        }
        info.build = Some(BuildInfo {
            id,
            label,
            channel,
            modset,
            mods,
        });
    }
    Some(info)
}

/// parseReply: None for anything that isn't a whole, checked answer.
pub fn read_reply(d: &[u8]) -> Option<Reply> {
    if d.len() < 9 || d[..5] != MAGIC {
        return None;
    }
    let size = usize::from(u16::from_le_bytes([d[5], d[6]]));
    if size < 9 || size > d.len() {
        return None;
    }
    if crc(&d[..size - 2]) != u16::from_le_bytes([d[size - 2], d[size - 1]]) {
        return None;
    }
    let end = size - 2;
    let mut at = 7;
    if at + 10 > end {
        return None;
    }
    let proto = u32::from_le_bytes(d[at..at + 4].try_into().ok()?);
    let (qflags, players, maxplayers) = (d[at + 4], d[at + 5], d[at + 6]);
    at += 10; // and sims, kai's stage and scenario numbers
    let name = kai_str(d, end, &mut at)?;
    kai_str(d, end, &mut at)?; // rom
    kai_str(d, end, &mut at)?; // mod
    Some(Reply {
        proto,
        qflags,
        players,
        maxplayers,
        name,
        info: read_block(&d[at..end]),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liveness {
    Asking,
    Up,
    Silent,
}

/// One row: the list's entry and what the server said last.
#[derive(Debug, Clone)]
pub struct Row {
    pub entry: ServerEntry,
    pub addr: String,
    pub live: Liveness,
    pub ping_ms: u32,
    pub reply: Option<Reply>,
    /// Another game or port: this install can't join it, so it isn't asked.
    pub foreign: bool,
}

impl Row {
    fn new(entry: ServerEntry) -> Self {
        let addr = format!("{}:{}", entry.host, entry.port);
        // netBrowseIsForeign: an entry naming neither is an operator's own, taken as fojo's
        let foreign = entry.game.as_deref().is_some_and(|g| g != "pd")
            || entry.client.as_deref().is_some_and(|c| c != "fojo");
        Self {
            entry,
            addr,
            live: Liveness::Asking,
            ping_ms: 0,
            reply: None,
            foreign,
        }
    }

    pub fn name(&self) -> &str {
        match &self.reply {
            Some(r) if !r.name.is_empty() => &r.name,
            _ => &self.entry.name,
        }
    }

    pub fn info(&self) -> Option<&Info> {
        self.reply.as_ref().and_then(|r| r.info.as_ref())
    }

    pub fn build(&self) -> Option<&BuildInfo> {
        self.info().and_then(|i| i.build.as_ref())
    }
}

/// "STAGE_AIRFORCEONE" -> "Airforceone": the helper has no stage table.
pub fn stage_label(row: &str) -> String {
    let s = row.strip_prefix("STAGE_").unwrap_or(row);
    let mut out = String::new();
    let mut up = true;
    for c in s.chars() {
        if c == '_' {
            out.push(' ');
            up = true;
        } else {
            out.push(if up { c } else { c.to_ascii_lowercase() });
            up = false;
        }
    }
    out
}

/// The list and the answers, shared with the task that asks.
pub type Rows = Arc<Mutex<Vec<Row>>>;

/// Ask every server in `file`, again every few seconds, until dropped.
pub struct Browser {
    pub rows: Rows,
    task: JoinHandle<()>,
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Browser {
    pub fn start(rt: &tokio::runtime::Handle, file: ServersFile) -> Self {
        let rows: Rows = Arc::new(Mutex::new(file.servers.into_iter().map(Row::new).collect()));
        let task = rt.spawn(ask(rows.clone()));
        Self { rows, task }
    }
}

async fn ask(rows: Rows) {
    let sock = match UdpSocket::bind("0.0.0.0:0").await {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("server list: no socket: {e}");
            return;
        }
    };
    // resolve once; a name that won't resolve is silent
    let wanted: Vec<(usize, String)> = rows
        .lock()
        .map(|r| {
            r.iter()
                .enumerate()
                .filter(|(_, r)| !r.foreign)
                .map(|(i, r)| (i, r.addr.clone()))
                .collect()
        })
        .unwrap_or_default();
    let mut targets: Vec<(usize, SocketAddr)> = Vec::new();
    for (i, addr) in wanted {
        let found = tokio::time::timeout(Duration::from_secs(5), tokio::net::lookup_host(addr))
            .await
            .ok()
            .and_then(|r| r.ok())
            .and_then(|mut a| a.find(SocketAddr::is_ipv4));
        match found {
            Some(a) => targets.push((i, a)),
            None => set(&rows, i, |r| r.live = Liveness::Silent),
        }
    }
    let mut asked: Vec<(Instant, u32)> = vec![(Instant::now(), 0); targets.len()];
    let mut buf = [0u8; 2048];
    loop {
        for (k, (i, a)) in targets.iter().enumerate() {
            if asked[k].1 >= SILENT_AFTER {
                set(&rows, *i, |r| r.live = Liveness::Silent);
            }
            let _ = sock.send_to(&question(), a).await;
            asked[k] = (Instant::now(), asked[k].1 + 1);
        }
        let until = Instant::now() + ASK_EVERY;
        while let Ok(Ok((n, from))) =
            tokio::time::timeout_at(until.into(), sock.recv_from(&mut buf)).await
        {
            let Some(reply) = read_reply(&buf[..n]) else {
                continue;
            };
            for (k, (i, a)) in targets.iter().enumerate() {
                if *a == from {
                    let ping = asked[k].0.elapsed().as_millis().min(60_000) as u32;
                    asked[k].1 = 0;
                    let reply = reply.clone();
                    set(&rows, *i, move |r| {
                        r.live = Liveness::Up;
                        r.ping_ms = ping;
                        r.reply = Some(reply);
                    });
                }
            }
        }
    }
}

fn set(rows: &Rows, i: usize, f: impl FnOnce(&mut Row)) {
    if let Ok(mut r) = rows.lock() {
        if let Some(row) = r.get_mut(i) {
            f(row);
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn put_kai(out: &mut Vec<u8>, s: &str) {
        if s.is_empty() {
            out.extend_from_slice(&[0, 0]);
            return;
        }
        out.extend_from_slice(&((s.len() + 1) as u16).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
        out.push(0);
    }

    fn put_fj(out: &mut Vec<u8>, s: &str) {
        out.push(s.len() as u8);
        out.extend_from_slice(s.as_bytes());
    }

    /// A version 2 block, as netBrowseInfoWrite lays it out.
    pub fn block(build: Option<[u8; 32]>, label: &str, channel: u8) -> Vec<u8> {
        let mut b = vec![
            MODE_TEAM,
            F_SIGNIN | F_INHUB,
            1,
            2,
            b'b',
            SEAT_TAKEN,
            b'c',
            0,
        ];
        b.extend_from_slice(&[0, 0, 2]); // captain kind, captains, mods
        b.extend_from_slice(&0x1234_5678u32.to_le_bytes());
        put_fj(&mut b, "STAGE_AIRFORCEONE");
        put_fj(&mut b, "");
        b.push(u8::from(build.is_some()));
        b.extend_from_slice(&build.unwrap_or([0; 32]));
        put_fj(&mut b, label);
        b.push(channel);
        b.extend_from_slice(&[0xab; 32]);
        b.push(2);
        for m in ["mod_one", "mod_two"] {
            put_fj(&mut b, m);
            b.extend_from_slice(&[7; 8]);
        }
        b.extend_from_slice(b"later"); // a later version's extra: stepped over
        let mut out = vec![b'F', b'J', 2];
        out.extend_from_slice(&(b.len() as u16).to_le_bytes());
        out.extend(b);
        out
    }

    /// A whole summary answer, as a fojo server sends it.
    pub fn answer(name: &str, flags: u8, block: &[u8]) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&105u32.to_le_bytes());
        body.extend_from_slice(&[flags, 1, 4, 0, 0, 0]);
        put_kai(&mut body, name);
        put_kai(&mut body, "rom");
        put_kai(&mut body, "");
        body.extend_from_slice(block);
        let size = 7 + body.len() + 2;
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&(size as u16).to_le_bytes());
        out.extend(body);
        let c = crc(&out);
        out.extend_from_slice(&c.to_le_bytes());
        out
    }

    #[test]
    fn reads_a_version_2_answer() {
        let r = read_reply(&answer(
            "lobby",
            QF_PASSWORD,
            &block(Some([0x11; 32]), "v1", 2),
        ))
        .unwrap();
        assert_eq!(
            (r.proto, r.qflags, r.players, r.maxplayers),
            (105, QF_PASSWORD, 1, 4)
        );
        assert_eq!(r.name, "lobby");
        let i = r.info.unwrap();
        assert_eq!(
            (i.mode, i.flags, i.difficulty),
            (MODE_TEAM, F_SIGNIN | F_INHUB, 1)
        );
        assert_eq!(i.seats, [(b'b', SEAT_TAKEN), (b'c', 0)]);
        assert_eq!(stage_label(&i.stage), "Airforceone");
        let b = i.build.unwrap();
        assert_eq!(b.id.as_deref(), Some("11".repeat(32).as_str()));
        assert_eq!((b.label.as_str(), b.channel), ("v1", 2));
        assert_eq!(b.modset, "ab".repeat(32));
        assert_eq!(b.mods, ["mod_one", "mod_two"]);
    }

    #[test]
    fn no_block_and_bad_answers() {
        let r = read_reply(&answer("kai", 0, &[])).unwrap();
        assert_eq!(r.info, None);
        let none = read_reply(&answer("s", 0, &block(None, "", 9))).unwrap();
        let b = none.info.unwrap().build.unwrap();
        assert_eq!((b.id, b.channel), (None, 0));

        let mut bad = answer("s", 0, &[]);
        let n = bad.len();
        bad[n - 1] ^= 1;
        assert_eq!(read_reply(&bad), None, "crc");
        assert_eq!(read_reply(&question()), None);
        assert_eq!(read_reply(b"PDQM\x01\xff\xff\0\0\0"), None);
        // a block that says it is longer than it is: the row stays, without info
        let mut cut = block(None, "", 0);
        cut[3] = 0xff;
        assert_eq!(read_reply(&answer("s", 0, &cut)).unwrap().info, None);
    }

    #[test]
    fn foreign_rows_are_marked() {
        let e = |game: Option<&str>, client: Option<&str>| ServerEntry {
            name: "x".into(),
            host: "h".into(),
            port: 1,
            game: game.map(Into::into),
            client: client.map(Into::into),
            ..serde_json::from_str(r#"{"name":"x","host":"h","port":1}"#).unwrap()
        };
        assert!(!Row::new(e(None, None)).foreign);
        assert!(!Row::new(e(Some("pd"), Some("fojo"))).foreign);
        assert!(Row::new(e(Some("ge"), None)).foreign);
        assert!(Row::new(e(Some("pd"), Some("pdz"))).foreign);
    }
}
