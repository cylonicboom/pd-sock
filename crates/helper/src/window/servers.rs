//! Servers: the list, one server, and Join. After "Fojo launcher: screens,
//! states and calls" section 3. Joining runs the server's build and never
//! moves `current` (ruled); a server that doesn't say which build it runs
//! is joined with the current build, and pd's own handshake turns away a
//! real mismatch.

use super::browse::{self, Liveness, Row};
use super::{copy, Action, Item, Screen, State, View};
use crate::builds::short;

/// Which build a join would run, or why there is no join.
pub enum JoinWith {
    /// A stored build: the server's own, or `current`.
    Build(String),
    No(&'static str),
}

pub fn join_with(st: &State, row: &Row) -> JoinWith {
    if st.playing().is_some() {
        return JoinWith::No(copy::ALREADY_PLAYING);
    }
    let Some(reply) = row.reply.as_ref().filter(|_| row.live == Liveness::Up) else {
        return JoinWith::No(match row.live {
            Liveness::Asking => copy::ASKING,
            _ => copy::SILENT,
        });
    };
    if reply.qflags & browse::QF_PASSWORD != 0 {
        return JoinWith::No(copy::NEEDS_PASSWORD);
    }
    if row.info().is_some_and(|i| i.flags & browse::F_SIGNIN != 0) && st.who.is_none() {
        return JoinWith::No(copy::SIGN_IN_FIRST);
    }
    match row.build().and_then(|b| b.id.as_deref()) {
        Some(id) if st.entry(id).is_some() => JoinWith::Build(id.to_string()),
        Some(_) => JoinWith::No(copy::NEEDS_BUILD),
        None => match st.current() {
            Some(_) => JoinWith::Build("current".into()),
            None => JoinWith::No(copy::NO_CURRENT_TO_JOIN),
        },
    }
}

fn row_state(st: &State, row: &Row) -> &'static str {
    match join_with(st, row) {
        JoinWith::Build(w) if w == "current" => copy::UNPUBLISHED_SERVER,
        JoinWith::Build(_) => copy::READY,
        JoinWith::No(why) => why,
    }
}

fn playing(row: &Row) -> String {
    match row.live {
        Liveness::Asking => return copy::ASKING.into(),
        Liveness::Silent => return copy::SILENT.into(),
        Liveness::Up => {}
    }
    let Some(i) = row.info() else {
        let busy = row
            .reply
            .as_ref()
            .is_some_and(|r| r.qflags & browse::QF_INPROGRESS != 0);
        return if busy { copy::IN_MATCH } else { copy::IN_LOBBY }.into();
    };
    let mut s = browse::stage_label(&i.stage);
    if i.mode == browse::MODE_TEAM {
        s.push_str(&format!(
            " ({})",
            copy::DIFFICULTY[usize::from(i.difficulty)]
        ));
    }
    s.push_str(" · ");
    s.push_str(if i.flags & browse::F_INHUB != 0 {
        copy::IN_LOBBY
    } else if i.mode == browse::MODE_TEAM {
        copy::IN_MISSION
    } else {
        copy::IN_MATCH
    });
    s
}

fn seats(row: &Row) -> String {
    let Some(r) = row.reply.as_ref().filter(|_| row.live == Liveness::Up) else {
        return "-".into();
    };
    match row.info().filter(|i| i.mode == browse::MODE_TEAM) {
        Some(i) => {
            let taken = i.seats.iter().filter(|s| s.1 == browse::SEAT_TAKEN).count();
            let buddies = i.seats.iter().filter(|s| s.1 == browse::SEAT_BUDDY).count();
            copy::seats(taken, i.seats.len(), buddies)
        }
        None => copy::seats(usize::from(r.players), usize::from(r.maxplayers), 0),
    }
}

pub fn list(st: &State) -> View {
    let mut lines = Vec::new();
    let mut items = Vec::new();
    match (&st.browser, &st.list_from) {
        (Some(b), Some(from)) => {
            lines.push(copy::list_from(from));
            let rows = b.rows.lock().map(|r| r.clone()).unwrap_or_default();
            for (i, row) in rows.iter().enumerate().filter(|(_, r)| !r.foreign) {
                let mut detail = vec![playing(row), seats(row)];
                if row.live == Liveness::Up {
                    detail.push(copy::ping(row.ping_ms));
                }
                if row.live == Liveness::Up {
                    detail.push(row_state(st, row).to_string());
                }
                items.push(
                    Item::new(row.name(), Action::Go(Screen::Server(i))).detail(detail.join(" · ")),
                );
            }
        }
        _ => lines.push(copy::NO_LIST.to_string()),
    }
    items.push(Item::new(copy::REFRESH, Action::RefreshServers));
    items.push(Item::new(copy::BACK, Action::Back));
    View {
        title: copy::SERVERS_TITLE.to_string(),
        lines,
        items,
        ..Default::default()
    }
}

pub fn one(st: &State, i: usize) -> View {
    let row = st
        .browser
        .as_ref()
        .and_then(|b| b.rows.lock().ok().and_then(|r| r.get(i).cloned()));
    let Some(row) = row else {
        return View {
            title: copy::SERVERS_TITLE.to_string(),
            lines: vec![],
            items: vec![Item::new(copy::BACK, Action::Back)],
            ..Default::default()
        };
    };
    let mut lines = vec![
        copy::address(&row.addr),
        format!("{} · {}", playing(&row), seats(&row)),
    ];
    if let Some(r) = row.reply.as_ref() {
        let mut f = vec![copy::protocol(r.proto)];
        if r.qflags & browse::QF_DEDICATED != 0 {
            f.push(copy::DEDICATED.into());
        }
        if r.qflags & browse::QF_PASSWORD != 0 {
            f.push(copy::PASSWORD.into());
        }
        lines.push(f.join(" · "));
    }
    if let Some(info) = row.info() {
        lines.push(
            match info.mode {
                browse::MODE_TEAM => copy::TEAM,
                browse::MODE_COMBAT => copy::COMBAT,
                _ => "?",
            }
            .to_string(),
        );
    }
    if let Some(b) = row.build() {
        let channel = copy::CHANNEL[usize::from(b.channel.min(2))];
        let id = b.id.as_deref().map(short).unwrap_or("-");
        lines.push(format!("{} · {id}", copy::server_build(&b.label, channel)));
        if !b.mods.is_empty() {
            lines.push(copy::server_mods(&b.mods.join(", ")));
        }
    }
    let join = match join_with(st, &row) {
        JoinWith::Build(_) => Item::new(copy::JOIN, Action::Join(i)).detail(row_state(st, &row)),
        JoinWith::No(why) => Item::new(copy::JOIN, Action::Back)
            .detail(why)
            .enabled(false),
    };
    View {
        title: row.name().to_string(),
        lines,
        items: vec![
            join,
            Item::new(copy::COPY_ADDRESS, Action::Copy(row.addr.clone())),
            Item::new(copy::BACK, Action::Back),
        ],
        ..Default::default()
    }
}
