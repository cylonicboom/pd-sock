//! Home: who is signed in, the current build, the modset, and the way to
//! everything else. Laid out after "Fojo launcher: screens, states and
//! calls" section 2, as one column (Deck and pad first).

use super::{copy, Action, Item, Screen, State, View};
use crate::builds::short;

pub fn view(st: &State) -> View {
    if st.entries.is_empty() {
        return first_run(st);
    }
    let mut lines = vec![st
        .who
        .as_deref()
        .map_or(copy::SIGNED_OUT.to_string(), copy::signed_in)];
    match st.current() {
        Some(e) => lines.push(copy::current_build(&e.label, e.channel, short(&e.id))),
        None => lines.push(format!("{} · {}", copy::NO_CURRENT, copy::NO_CURRENT_HINT)),
    }
    // no channel index is published yet, so there is nothing to check against
    lines.push(copy::UPDATE_NOT_BUILT.to_string());
    lines.push(copy::modset(
        st.prefs.modlist.as_deref().unwrap_or(copy::MODSET_DEFAULT),
    ));

    let play = Item::new(copy::PLAY, Action::Play)
        .enabled(st.current().is_some() && st.playing().is_none());
    let mut items = vec![
        play,
        Item::new(copy::SERVERS, Action::Go(Screen::Servers)),
        Item::new(copy::HOST, Action::Go(Screen::Host)),
        // picked before pd boots (ruled Dec 17); player modlists don't exist yet
        Item::new(copy::MODSET, Action::Go(Screen::Modset)),
    ];
    if st.prefs.advanced {
        items.push(Item::new(copy::BUILDS, Action::Go(Screen::Builds)));
    }
    items.push(Item::new(copy::SETTINGS, Action::Go(Screen::Settings)));
    items.push(Item::new(copy::SIGN_IN, Action::Go(Screen::SignIn)));
    items.push(Item::new(copy::QUIT, Action::Quit));

    View {
        title: copy::HOME_TITLE.to_string(),
        lines,
        items,
        ..Default::default()
    }
}

/// Nothing in the store yet: get the game first. Laid out only; fetching
/// waits on a published channel index and installing on the ROM drawer.
fn first_run(st: &State) -> View {
    let mut items = vec![
        Item::new(copy::GET_GAME, Action::Back)
            .detail(copy::FETCH_NO_INDEX)
            .enabled(false),
        Item::new(copy::ROM_DRAWER, Action::Back).not_built(),
    ];
    if st.prefs.advanced {
        items.push(Item::new(copy::BUILDS, Action::Go(Screen::Builds)));
    }
    items.push(Item::new(copy::SETTINGS, Action::Go(Screen::Settings)));
    items.push(Item::new(copy::QUIT, Action::Quit));
    View {
        title: copy::FIRST_RUN_TITLE.to_string(),
        lines: vec![copy::FIRST_RUN.to_string()],
        items,
        ..Default::default()
    }
}

/// The modset, picked before pd boots (ruled Dec 17). Laid out only: there
/// are no player modlists to pick from yet, so the build's own is it.
pub fn modset(st: &State) -> View {
    View {
        title: copy::MODSET.to_string(),
        lines: vec![copy::modset(
            st.prefs.modlist.as_deref().unwrap_or(copy::MODSET_DEFAULT),
        )],
        items: vec![
            Item::new(copy::MODSET_DEFAULT, Action::Back).not_built(),
            Item::new(copy::MODSET_MINE, Action::Back).not_built(),
            Item::new(copy::BACK, Action::Back),
        ],
        ..Default::default()
    }
}
