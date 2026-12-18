//! Settings: the shared save folder, the advanced switch, and the pieces
//! whose back ends don't exist yet, laid out and switched off. After
//! "Fojo launcher: screens, states and calls" section 8. No test-builds
//! toggle: players are asked when they join a test-build server (ruled
//! Dec 17).

use super::{copy, Action, Item, State, View};

pub fn view(st: &State) -> View {
    let folder = st
        .save_dir()
        .map(|d| d.display().to_string())
        .unwrap_or_else(|e| format!("{e:#}"));
    let lines = vec![
        copy::save_folder(&folder),
        copy::helper_version(env!("CARGO_PKG_VERSION")),
        copy::HELPER_UPDATE_NOT_BUILT.to_string(),
    ];
    let onoff = if st.prefs.advanced {
        copy::ON
    } else {
        copy::OFF
    };
    let items = vec![
        Item::new(copy::SAVE_FOLDER, Action::OpenSaveFolder),
        // a folder picker that works with a pad is its own piece of work
        Item::new(copy::SAVE_FOLDER_CHANGE, Action::Back).not_built(),
        Item::new(copy::ADVANCED, Action::ToggleAdvanced).detail(onoff),
        // pd reads the ROM only from $B/roms today (romdata.c:552)
        Item::new(copy::ROM_DRAWER, Action::Back).not_built(),
        Item::new(copy::STEAM_ENTRY, Action::Back).not_built(),
        Item::new(copy::BACK, Action::Back),
    ];
    View {
        title: copy::SETTINGS_TITLE.to_string(),
        lines,
        items,
        ..Default::default()
    }
}
