//! Every word the launcher window shows. They are first drafts: the
//! launcher's name, title and copy are Catherine's to write, here and only
//! here. Code elsewhere in `window/` never spells out text a player reads.

pub const WINDOW_TITLE: &str = "fojo";

// home
pub const HOME_TITLE: &str = "fojo";
pub const PLAY: &str = "Play";
pub const SERVERS: &str = "Servers";
pub const HOST: &str = "Host";
pub const MODSET: &str = "Modset";
pub const BUILDS: &str = "Builds";
pub const SETTINGS: &str = "Settings";
pub const SIGN_IN: &str = "Sign in";
pub const QUIT: &str = "Quit";
pub const NOT_BUILT: &str = "not built yet";
pub const BACK: &str = "Back";

// builds (behind the advanced switch)
pub const BUILDS_TITLE: &str = "Builds";
pub const BUILDS_EMPTY: &str = "no builds in the store yet";
pub const FETCH: &str = "Get a build";
pub const FETCH_NO_INDEX: &str = "no build index is published yet";
pub const CLEAN_UP: &str = "Clean up";
pub const CLEAN_UP_TITLE: &str = "Clean up";
pub const CLEAN_UP_NOTHING: &str = "nothing to remove: every build is pinned or current";
pub const CLEAN_UP_KEEPS: &str = "pinned builds and the current one stay";
pub const CLEAN_UP_GO: &str = "Remove these";
pub const MAKE_CURRENT: &str = "Make current";
pub const IS_CURRENT: &str = "this is the current build";
pub const PIN: &str = "Pin (keep through clean up)";
pub const UNPIN: &str = "Unpin";
pub const CHECK: &str = "Check every file";
pub const CURRENT_TAG: &str = "current";
pub const PINNED_TAG: &str = "pinned";
pub const DEV_TREE: &str = "working tree · can't be played from here yet";
pub const BUSY: &str = "working…";

pub fn build_row(label: &str, channel: &str) -> String {
    format!("{label} · {channel}")
}
pub fn build_detail(id: &str, platform: &str, size: &str, tags: &str) -> String {
    format!("{id} · {platform} · {size}{tags}")
}
pub fn would_remove(label: &str, id: &str) -> String {
    format!("will remove {label} ({id})")
}
pub fn now_current(label: &str) -> String {
    format!("{label} is now the current build")
}
pub fn pinned(label: &str) -> String {
    format!("pinned {label}")
}
pub fn unpinned(label: &str) -> String {
    format!("unpinned {label}")
}
pub fn checked(label: &str, files: usize) -> String {
    format!("{label}: all {files} files are as built")
}
pub fn removed(n: usize) -> String {
    format!("removed {n} builds")
}

// servers
pub const SERVERS_TITLE: &str = "Servers";
pub const NO_LIST: &str = "no server list yet: fojo-helper servers --url <address>";
pub const REFRESH: &str = "Ask again";
pub const ASKING: &str = "asking…";
pub const SILENT: &str = "not answering";
pub const IN_LOBBY: &str = "in the lobby";
pub const IN_MATCH: &str = "in a match";
pub const IN_MISSION: &str = "in a mission";
pub const TEAM: &str = "Team Missions";
pub const COMBAT: &str = "Combat Simulator";
pub const JOIN: &str = "Join";
pub const DEDICATED: &str = "dedicated";
pub const PASSWORD: &str = "password";
pub const COPY_ADDRESS: &str = "Copy address";
pub const READY: &str = "Ready";
pub const NEEDS_BUILD: &str = "Needs build: getting builds isn't built yet";
pub const UNPUBLISHED_SERVER: &str = "Unpublished build: joins with your current build";
pub const NEEDS_PASSWORD: &str = "Needs a password: typing one isn't built yet";
pub const SIGN_IN_FIRST: &str = "Needs sign-in: sign in first";
pub const NO_CURRENT_TO_JOIN: &str = "Needs a current build to join with";
pub const ALREADY_PLAYING: &str = "a game is already running";
pub const DIFFICULTY: [&str; 4] = ["Agent", "Special Agent", "Perfect Agent", "Perfect Dark"];
pub const CHANNEL: [&str; 3] = ["unpublished", "stable", "test"];

pub fn seats(taken: usize, of: usize, buddies: usize) -> String {
    if buddies > 0 {
        format!("{taken}/{of} +{buddies} buddy")
    } else {
        format!("{taken}/{of}")
    }
}
pub fn ping(ms: u32) -> String {
    format!("{ms} ms")
}
pub fn server_build(label: &str, channel: &str) -> String {
    format!("build: {label} · {channel}")
}
pub fn server_mods(mods: &str) -> String {
    format!("mods: {mods}")
}
pub fn protocol(p: u32) -> String {
    format!("protocol {p}")
}
pub fn address(a: &str) -> String {
    format!("address: {a}")
}
pub fn copied(a: &str) -> String {
    format!("copied {a}")
}
pub fn joining(name: &str, label: &str) -> String {
    format!("joining {name} with {label}")
}
pub fn list_from(path: &str) -> String {
    format!("list: {path}")
}

// sign in
pub const SIGN_IN_TITLE: &str = "Sign in";
pub const SIGN_IN_ASKING: &str = "asking for a code…";
pub const SIGN_IN_HOW: &str = "on your phone or any browser, go to the address and type the code";
pub const OPEN_BROWSER: &str = "Open a browser here";
pub const CANCEL: &str = "Cancel";
pub const TRY_AGAIN: &str = "Try again";
pub const SIGN_IN_CANCELLED: &str = "cancelled";
pub const NO_AUTH: &str =
    "no sign-in address yet: run fojo-helper login --code --auth <address> once";

pub fn sign_in_url(url: &str) -> String {
    format!("address: {url}")
}
pub fn good_for(m: i64, s: i64) -> String {
    format!("good for {m}:{s:02}")
}
pub fn sign_in_done(who: &str) -> String {
    format!("signed in as {who}")
}
pub fn sign_in_failed(why: &str) -> String {
    format!("sign-in didn't work: {why}")
}

// first run, modset
pub const FIRST_RUN_TITLE: &str = "Welcome";
pub const FIRST_RUN: &str = "there's no game here yet";
pub const GET_GAME: &str = "Get the game";
pub const MODSET_MINE: &str = "your own modlists";

// update notice
pub const NOTICE_TITLE: &str = "Your game was updated";
pub const OK: &str = "OK";

// host
pub const HOST_TITLE: &str = "Host";
pub const HOST_MODE_COMBAT: &str = "Combat Simulator";
pub const HOST_OPEN: &str = "open";
pub const HOST_QUIET: &str = "quiet";
pub const HOST_OPEN_IS: &str = "listed, and the router is asked to open the port";
pub const HOST_QUIET_IS: &str = "not listed, no router port: people join by your address";
pub const HOST_ANYONE: &str = "anyone";
pub const HOST_SIGNED_IN: &str = "signed-in players";
pub const HOST_TEAM: &str = "Team Missions";
pub const HOST_TEAM_WAITS: &str = "not yet: host Team Missions from the game";
pub const HOST_START: &str = "Start hosting";

pub fn host_reach(r: &str) -> String {
    format!("reach: {r}")
}
pub fn host_who(w: &str) -> String {
    format!("who can join: {w}")
}
pub fn hosting(label: &str) -> String {
    format!("hosting with {label}")
}

// settings
pub const SETTINGS_TITLE: &str = "Settings";
pub const SAVE_FOLDER: &str = "Open the save folder";
pub const SAVE_FOLDER_CHANGE: &str = "Change the save folder";
pub const ROM_DRAWER: &str = "ROM drawer";
pub const ADVANCED: &str = "Advanced: show Builds";
pub const STEAM_ENTRY: &str = "Steam Library entry";
pub const ON: &str = "on";
pub const OFF: &str = "off";
pub const HELPER_UPDATE_NOT_BUILT: &str = "helper updates: not built yet";

pub fn save_folder(path: &str) -> String {
    format!("saves and pd.ini: {path}")
}
pub fn helper_version(v: &str) -> String {
    format!("fojo-helper {v}")
}

pub const NO_CURRENT: &str = "no current build";
pub const NO_CURRENT_HINT: &str = "pick one under Builds";
pub const UPDATE_NOT_BUILT: &str = "update check: not built yet";
pub const SIGNED_OUT: &str = "not signed in";
pub const MODSET_DEFAULT: &str = "the build's default";

pub fn signed_in(who: &str) -> String {
    format!("signed in as {who}")
}
pub fn current_build(label: &str, channel: &str, id: &str) -> String {
    format!("current build: {label} · {channel} · {id}")
}
pub fn modset(name: &str) -> String {
    format!("modset: {name}")
}
pub fn playing(label: &str) -> String {
    format!("playing {label}")
}
pub fn game_ended(code: i32) -> String {
    format!("the game ended (status {code})")
}
pub fn failed(what: &str) -> String {
    format!("that didn't work: {what}")
}
