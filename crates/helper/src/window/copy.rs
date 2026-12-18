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

// servers
pub const SERVERS_TITLE: &str = "PLACEHOLDER Servers";
pub const NO_LIST: &str = "PLACEHOLDER no server list yet: fojo-helper servers --url <address>";
pub const REFRESH: &str = "PLACEHOLDER Ask again";
pub const ASKING: &str = "PLACEHOLDER asking…";
pub const SILENT: &str = "PLACEHOLDER not answering";
pub const IN_LOBBY: &str = "PLACEHOLDER in the lobby";
pub const IN_MATCH: &str = "PLACEHOLDER in a match";
pub const IN_MISSION: &str = "PLACEHOLDER in a mission";
pub const TEAM: &str = "PLACEHOLDER Team Missions";
pub const COMBAT: &str = "PLACEHOLDER Combat Simulator";
pub const JOIN: &str = "PLACEHOLDER Join";
pub const DEDICATED: &str = "PLACEHOLDER dedicated";
pub const PASSWORD: &str = "PLACEHOLDER password";
pub const COPY_ADDRESS: &str = "PLACEHOLDER Copy address";
pub const READY: &str = "PLACEHOLDER Ready";
pub const NEEDS_BUILD: &str = "PLACEHOLDER Needs build: getting builds isn't built yet";
pub const UNPUBLISHED_SERVER: &str = "PLACEHOLDER Unpublished build: joins with your current build";
pub const NEEDS_PASSWORD: &str = "PLACEHOLDER Needs a password: typing one isn't built yet";
pub const SIGN_IN_FIRST: &str = "PLACEHOLDER Needs sign-in: sign in first";
pub const NO_CURRENT_TO_JOIN: &str = "PLACEHOLDER Needs a current build to join with";
pub const ALREADY_PLAYING: &str = "PLACEHOLDER a game is already running";
pub const DIFFICULTY: [&str; 4] = [
    "PLACEHOLDER Agent",
    "PLACEHOLDER Special Agent",
    "PLACEHOLDER Perfect Agent",
    "PLACEHOLDER Perfect Dark",
];
pub const CHANNEL: [&str; 3] = [
    "PLACEHOLDER unpublished",
    "PLACEHOLDER stable",
    "PLACEHOLDER test",
];

pub fn seats(taken: usize, of: usize, buddies: usize) -> String {
    if buddies > 0 {
        format!("{taken}/{of} +{buddies} PLACEHOLDER buddy")
    } else {
        format!("{taken}/{of}")
    }
}
pub fn ping(ms: u32) -> String {
    format!("{ms} ms")
}
pub fn server_build(label: &str, channel: &str) -> String {
    format!("PLACEHOLDER build: {label} · {channel}")
}
pub fn server_mods(mods: &str) -> String {
    format!("PLACEHOLDER mods: {mods}")
}
pub fn protocol(p: u32) -> String {
    format!("PLACEHOLDER protocol {p}")
}
pub fn address(a: &str) -> String {
    format!("PLACEHOLDER address: {a}")
}
pub fn copied(a: &str) -> String {
    format!("PLACEHOLDER copied {a}")
}
pub fn joining(name: &str, label: &str) -> String {
    format!("PLACEHOLDER joining {name} with {label}")
}
pub fn list_from(path: &str) -> String {
    format!("PLACEHOLDER list: {path}")
}

// sign in
pub const SIGN_IN_TITLE: &str = "PLACEHOLDER Sign in";
pub const SIGN_IN_ASKING: &str = "PLACEHOLDER asking for a code…";
pub const SIGN_IN_HOW: &str =
    "PLACEHOLDER on your phone or any browser, go to the address and type the code";
pub const OPEN_BROWSER: &str = "PLACEHOLDER Open a browser here";
pub const CANCEL: &str = "PLACEHOLDER Cancel";
pub const TRY_AGAIN: &str = "PLACEHOLDER Try again";
pub const SIGN_IN_CANCELLED: &str = "PLACEHOLDER cancelled";
pub const NO_AUTH: &str =
    "PLACEHOLDER no sign-in address yet: run fojo-helper login --code --auth <address> once";

pub fn sign_in_url(url: &str) -> String {
    format!("PLACEHOLDER address: {url}")
}
pub fn good_for(m: i64, s: i64) -> String {
    format!("PLACEHOLDER good for {m}:{s:02}")
}
pub fn sign_in_done(who: &str) -> String {
    format!("PLACEHOLDER signed in as {who}")
}
pub fn sign_in_failed(why: &str) -> String {
    format!("PLACEHOLDER sign-in didn't work: {why}")
}

// first run, modset
pub const FIRST_RUN_TITLE: &str = "PLACEHOLDER Welcome";
pub const FIRST_RUN: &str = "PLACEHOLDER there's no game here yet";
pub const GET_GAME: &str = "PLACEHOLDER Get the game";
pub const MODSET_MINE: &str = "PLACEHOLDER your own modlists";

// update notice
pub const NOTICE_TITLE: &str = "PLACEHOLDER Your game was updated";
pub const OK: &str = "PLACEHOLDER OK";

// host
pub const HOST_TITLE: &str = "PLACEHOLDER Host";
pub const HOST_MODE_COMBAT: &str = "PLACEHOLDER Combat Simulator";
pub const HOST_OPEN: &str = "PLACEHOLDER open";
pub const HOST_QUIET: &str = "PLACEHOLDER quiet";
pub const HOST_OPEN_IS: &str = "PLACEHOLDER listed, and the router is asked to open the port";
pub const HOST_QUIET_IS: &str =
    "PLACEHOLDER not listed, no router port: people join by your address";
pub const HOST_ANYONE: &str = "PLACEHOLDER anyone";
pub const HOST_SIGNED_IN: &str = "PLACEHOLDER signed-in players";
pub const HOST_TEAM: &str = "PLACEHOLDER Team Missions";
pub const HOST_TEAM_WAITS: &str = "PLACEHOLDER not yet: host Team Missions from the game";
pub const HOST_START: &str = "PLACEHOLDER Start hosting";

pub fn host_reach(r: &str) -> String {
    format!("PLACEHOLDER reach: {r}")
}
pub fn host_who(w: &str) -> String {
    format!("PLACEHOLDER who can join: {w}")
}
pub fn hosting(label: &str) -> String {
    format!("PLACEHOLDER hosting with {label}")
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
