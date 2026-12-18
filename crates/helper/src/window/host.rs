//! Host a game from this machine: the current build's pd with `--host`.
//! Only what pd's flags can say (net.c netInit): `--no-advertise
//! --no-upnp` keeps it off the master list and the router, `--verify
//! required` asks players to sign in. The Host tab's LAN-only reach
//! (g_NetHostReach) has no flag, and `--team` wants a stage number, so
//! Team Missions waits here; both are on the board as a decision.

use super::{copy, Action, Item, State, View};

/// What the picks add to pd's command line.
pub fn args(quiet: bool, signin: bool) -> Vec<std::ffi::OsString> {
    let mut a: Vec<std::ffi::OsString> = vec!["--host".into()];
    if quiet {
        a.extend(["--no-advertise".into(), "--no-upnp".into()]);
    }
    if signin {
        a.extend(["--verify".into(), "required".into()]);
    }
    a
}

pub fn view(st: &State) -> View {
    let (quiet, signin) = (st.prefs.host_quiet, st.prefs.host_signin);
    let current = st.current();
    let mut lines = vec![copy::HOST_MODE_COMBAT.to_string()];
    match &current {
        Some(e) => lines.push(copy::current_build(
            &e.label,
            e.channel,
            crate::builds::short(&e.id),
        )),
        None => lines.push(copy::NO_CURRENT.to_string()),
    }
    let start = Item::new(copy::HOST_START, Action::Host);
    let start = match (&current, st.playing()) {
        (None, _) => start.detail(copy::NO_CURRENT).enabled(false),
        (_, Some(_)) => start.detail(copy::ALREADY_PLAYING).enabled(false),
        _ => start,
    };
    View {
        title: copy::HOST_TITLE.to_string(),
        lines,
        items: vec![
            Item::new(
                copy::host_reach(if quiet {
                    copy::HOST_QUIET
                } else {
                    copy::HOST_OPEN
                }),
                Action::ToggleHostQuiet,
            )
            .detail(if quiet {
                copy::HOST_QUIET_IS
            } else {
                copy::HOST_OPEN_IS
            }),
            Item::new(
                copy::host_who(if signin {
                    copy::HOST_SIGNED_IN
                } else {
                    copy::HOST_ANYONE
                }),
                Action::ToggleHostSignIn,
            ),
            Item::new(copy::HOST_TEAM, Action::Back)
                .detail(copy::HOST_TEAM_WAITS)
                .enabled(false),
            start,
            Item::new(copy::BACK, Action::Back),
        ],
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn picks_to_flags() {
        let s = |q, v| {
            super::args(q, v)
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(s(false, false), "--host");
        assert_eq!(s(true, false), "--host --no-advertise --no-upnp");
        assert_eq!(s(false, true), "--host --verify required");
    }
}
