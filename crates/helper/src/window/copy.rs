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

// builds (behind the advanced switch)
pub const BUILDS_TITLE: &str = "PLACEHOLDER Builds";
pub const BUILDS_EMPTY: &str = "PLACEHOLDER no builds in the store yet";
pub const FETCH: &str = "PLACEHOLDER Get a build";
pub const FETCH_NO_INDEX: &str = "PLACEHOLDER no build index is published yet";
pub const CLEAN_UP: &str = "PLACEHOLDER Clean up";
pub const CLEAN_UP_TITLE: &str = "PLACEHOLDER Clean up";
pub const CLEAN_UP_NOTHING: &str =
    "PLACEHOLDER nothing to remove: every build is pinned or current";
pub const CLEAN_UP_KEEPS: &str = "PLACEHOLDER pinned builds and the current one stay";
pub const CLEAN_UP_GO: &str = "PLACEHOLDER Remove these";
pub const MAKE_CURRENT: &str = "PLACEHOLDER Make current";
pub const IS_CURRENT: &str = "PLACEHOLDER this is the current build";
pub const PIN: &str = "PLACEHOLDER Pin (keep through clean up)";
pub const UNPIN: &str = "PLACEHOLDER Unpin";
pub const CHECK: &str = "PLACEHOLDER Check every file";
pub const CURRENT_TAG: &str = "PLACEHOLDER current";
pub const PINNED_TAG: &str = "PLACEHOLDER pinned";
pub const DEV_TREE: &str = "PLACEHOLDER working tree · can't be played from here yet";
pub const BUSY: &str = "PLACEHOLDER working…";

pub fn build_row(label: &str, channel: &str) -> String {
    format!("{label} · {channel}")
}
pub fn build_detail(id: &str, platform: &str, size: &str, tags: &str) -> String {
    format!("{id} · {platform} · {size}{tags}")
}
pub fn would_remove(label: &str, id: &str) -> String {
    format!("PLACEHOLDER will remove {label} ({id})")
}
pub fn now_current(label: &str) -> String {
    format!("PLACEHOLDER {label} is now the current build")
}
pub fn pinned(label: &str) -> String {
    format!("PLACEHOLDER pinned {label}")
}
pub fn unpinned(label: &str) -> String {
    format!("PLACEHOLDER unpinned {label}")
}
pub fn checked(label: &str, files: usize) -> String {
    format!("PLACEHOLDER {label}: all {files} files are as built")
}
pub fn removed(n: usize) -> String {
    format!("PLACEHOLDER removed {n} builds")
}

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
