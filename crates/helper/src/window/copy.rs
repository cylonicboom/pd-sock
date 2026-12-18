//! Every word the launcher window shows. All of it is PLACEHOLDER: the
//! launcher's name, title and copy are Catherine's to write, here and only
//! here. Code elsewhere in `window/` never spells out text a player reads.

pub const WINDOW_TITLE: &str = "PLACEHOLDER fojo";

// home
pub const HOME_TITLE: &str = "PLACEHOLDER fojo";
pub const PLAY: &str = "PLACEHOLDER Play";
pub const SERVERS: &str = "PLACEHOLDER Servers";
pub const HOST: &str = "PLACEHOLDER Host";
pub const MODSET: &str = "PLACEHOLDER Modset";
pub const BUILDS: &str = "PLACEHOLDER Builds";
pub const SETTINGS: &str = "PLACEHOLDER Settings";
pub const SIGN_IN: &str = "PLACEHOLDER Sign in";
pub const QUIT: &str = "PLACEHOLDER Quit";
pub const NOT_BUILT: &str = "PLACEHOLDER not built yet";
pub const BACK: &str = "PLACEHOLDER Back";

// settings
pub const SETTINGS_TITLE: &str = "PLACEHOLDER Settings";
pub const SAVE_FOLDER: &str = "PLACEHOLDER Open the save folder";
pub const SAVE_FOLDER_CHANGE: &str = "PLACEHOLDER Change the save folder";
pub const ROM_DRAWER: &str = "PLACEHOLDER ROM drawer";
pub const ADVANCED: &str = "PLACEHOLDER Advanced: show Builds";
pub const STEAM_ENTRY: &str = "PLACEHOLDER Steam Library entry";
pub const ON: &str = "PLACEHOLDER on";
pub const OFF: &str = "PLACEHOLDER off";
pub const HELPER_UPDATE_NOT_BUILT: &str = "PLACEHOLDER helper updates: not built yet";

pub fn save_folder(path: &str) -> String {
    format!("PLACEHOLDER saves and pd.ini: {path}")
}
pub fn helper_version(v: &str) -> String {
    format!("PLACEHOLDER fojo-helper {v}")
}

pub const NO_CURRENT: &str = "PLACEHOLDER no current build";
pub const NO_CURRENT_HINT: &str = "PLACEHOLDER pick one under Builds";
pub const UPDATE_NOT_BUILT: &str = "PLACEHOLDER update check: not built yet";
pub const SIGNED_OUT: &str = "PLACEHOLDER not signed in";
pub const MODSET_DEFAULT: &str = "PLACEHOLDER the build's default";

pub fn signed_in(who: &str) -> String {
    format!("PLACEHOLDER signed in as {who}")
}
pub fn current_build(label: &str, channel: &str, id: &str) -> String {
    format!("PLACEHOLDER current build: {label} · {channel} · {id}")
}
pub fn modset(name: &str) -> String {
    format!("PLACEHOLDER modset: {name}")
}
pub fn playing(label: &str) -> String {
    format!("PLACEHOLDER playing {label}")
}
pub fn game_ended(code: i32) -> String {
    format!("PLACEHOLDER the game ended (status {code})")
}
pub fn failed(what: &str) -> String {
    format!("PLACEHOLDER that didn't work: {what}")
}
