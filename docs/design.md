# design

how pd-sock fits around the game, in detail. the game tree is
[pd-friends-of-joanna](https://github.com/cylonicboom/pd-friends-of-joanna);
its netplay branch is called fojo-net here, and paths like
`port/src/net/netapi.c` are in that tree.

## the seam

pd implements each feature once, keyed on opaque principal strings, and
reads at a seam made of **files on disk** and **one local UDP channel** (the
intercom). these services fill that seam. the test for every design: stop
the sidecar and the server keeps sailing on whatever the files last said.

pd never parses a DID, never resolves a handle, never speaks HTTP.

| surface | what pd reads or writes | who fills it |
|---|---|---|
| `standing.list` | standing captains, one principal per line (`Captain.StandingFile`) | sidecar, from `servers.json` |
| `servers.json` | the directory; the lobby reads a local copy | operator publishes; helper fetches |
| `pd.log` | the diary; `CAPTAIN …` lines among the rest, kept forever | pd writes; sidecar tails |
| `api.json` + loopback UDP | the intercom: console lines in, JSON out, events to a subscriber | pd owns; sidecar talks |
| `--ticket` / ticket file | a signed sign-in ticket | helper obtains; pd hands to sidecar in a `join` event |
| `pass.json` | a sign-in pass good for weeks, and the device key it is bound to (private, 0600) | helper obtains; pd signs the server's challenge with the key and hands pass + proof to the sidecar in the same `join` event |
| `revoked.list` | device keys whose passes are refused, one per line (`SIDECAR_REVOKED_FILE`) | operator edits; sidecar reads at each join |

principals pd compares byte-for-byte:

```
account:did:plc:…    set only by a verdict from the sidecar
pk:<base64>          an ed25519 public key the client proved on join (the captain key)
uuid:<v7>            a pak id. an identifier, never a credential; refused in standing lists
```

## the picture

```mermaid
flowchart LR
  subgraph player["player's machine"]
    helper["fojo-helper<br/>login · ticket · servers"]
    pdc["pd (client)<br/>--ticket · servers.json · pk sig"]
    helper -- "writes ticket.json, servers.json (files)" --> pdc
  end
  subgraph box["dedicated box"]
    pds["pd (dedicated server)<br/>Captain.Standing in pd.ini · election · rights table"]
    subgraph seam["THE SEAM"]
      standing[("standing.list<br/>pk: / account:")]
      diary[("pd.log<br/>CAPTAIN … lines")]
      api[("api.json + UDP :27101<br/>the intercom, loopback")]
      status[("status.json")]
    end
    sidecar["sidecar<br/>copies the list · tails the diary · answers verdicts"]
    pds -- "reads ∪ pd.ini" --> standing
    pds -- "appends" --> diary
    sidecar -- "writes, atomic" --> standing
    sidecar -- "tails" --> diary
    sidecar -- "writes" --> status
    sidecar <-- "reload nudge · join → verdict" --> api
    api --- pds
  end
  subgraph op["operator's https host"]
    auth["auth<br/>atproto OAuth → ticket · /pubkey"]
    servers[("servers.json<br/>name · host · standing[] · captain")]
    pdsas["Bluesky PDS / AS<br/>not ours"]
    auth <-- "PAR · PKCE · DPoP, learns the DID" --> pdsas
  end
  helper <-- "browser: /login … /callback → ticket to 127.0.0.1:port" --> auth
  helper -. "fetches over HTTPS" .-> servers
  sidecar -- "polls 60s" --> servers
  sidecar -. "GET /pubkey once, pinned" .-> auth
  pdc == "kai's wire: join + ticket + pk signature" ==> pds
```

the barebones tier is the two pd boxes and `pd.ini`. everything else is
absent; `pk:` entries still work, `account:` entries go inert. nothing in
pd ever speaks HTTP or reads a DID.

## two tiers

- **barebones**: the pd binary, `pd.ini`, maybe `--console`. no sidecar,
  no helper, nothing from this repo. direct `host:port` join, LAN,
  offline, nettest. captaincy by `pk:` entries in `pd.ini`.
- **atproto**: barebones plus a `sidecar` on the box and `fojo-helper` on
  the player's machine. identity is a DID from Bluesky sign-in via `auth`,
  carried in a ticket (ten minutes, a bearer string) or a pass (thirty
  days, useless without the key file on the player's machine: see
  "the pass" below). the standing list comes from `servers.json`.

a config written for one tier loads on the other: `account:` entries go
inert where nothing verifies, `pk:` entries work everywhere.

## crates

| crate | binary | runs where | does |
|---|---|---|---|
| `listing` | — | — | the server list as data: the entry shape, when a row counts as up or stale, the filters, the row JSON. no network, files or clock, so it also builds for `wasm32-unknown-unknown` (ci builds it there) |
| `sockcore` | — | — | what any game's services share, with no game in it: principals and `servers.json` (re-exported from `listing`), the standing file, tickets, passes, the wire prefixes they carry, the verdict check |
| `pdseam` | — | — | pd's side of the seam: the intercom client, the diary tailer, the loop that answers pd's join events with sockcore's check |
| `sidecar` | `sidecar` | next to each dedicated pd | copies the standing list from `servers.json` into the file pd reads and nudges pd; tails the diary into `status.json`; answers join verdicts |
| `auth` | `auth` | one, on the operator's HTTPS host | the atproto OAuth flow; issues tickets and passes; serves its public key |
| `helper` | `fojo-helper` | the player's machine | `login` via `auth`, keeps the ticket, the pass and the device key, fetches `servers.json` to a local file; `verify` answers joins for a host with no sidecar; keeps the build store (`builds`) |

the rest of the tree:

| path | what |
|---|---|
| `lexicons/` | the atproto record schemas (`institute.baeddel.net.server`, `.captains`, `.build`) |
| `lan/` | a private PLC + PDS + the lobbies, for running the atproto tier with nothing on bsky.social. see "the LAN stack" |
| `deploy/` | Dockerfiles and compose files: pd, sidecar, auth. see "deploy" |
| `bin/` | `fojo-up`, `fojo-down`, `fojo-status`, `fojo-logs`, …: operator shortcuts over `lan/` and `deploy/`, one line of help at the top of each |
| `e2e/` | the real game server and the real sidecar together. see "with the game in the loop" |

atproto is the only identity provider. a player who does not want a Bluesky
account gets captaincy through a captain key (`pk:`) and plays unverified
for everything else.

## status

in public testing. the pd side of the intercom is built (fojo-net's
`port/src/net/netapi.c`) and `pdseam::intercom` speaks its grammar;
`e2e/run.sh` runs a real pd dedicated server against the real sidecar. the
sidecar still works on files alone when `api.json` is absent.

`cargo test --workspace` runs about 140 tests across the crates, with no
network and no game.

| piece | verified how | not verified |
|---|---|---|
| `listing` | unit tests; a wasm32 build | anything drawing its rows: no face uses `rows` yet, and nothing writes the `beat_at` it reads |
| `sockcore` | unit tests | |
| `pdseam` | unit tests; intercom client against a fake UDP pd | |
| `sidecar` | end to end against a fake UDP pd, SIGTERM clean; the built binary against a stub pd on the wire (`tests/verdict_wire.rs`); a real pd in `e2e/run.sh` | handle-based standing entries (by design there are none) |
| `auth` | unit tests; `/login` through PAR ran live against bsky.social; the whole flow through `/callback` to a ticket against the `lan/` stack (headless browser, private CA, handle login via well-known, production `client_id` doc fetch) | the same flow against bsky.social (needs a human and a public host) |
| `fojo-helper` | loopback listener driven over a real TcpStream; `verify` against a stub pd on the wire (`tests/verify_wire.rs`); the build store against archives made by fojo-net's own `dossier.py` and `bundle.sh` | a real `auth` round trip; a build fetched from a real release; the store on mac or windows (it type-checks for both) |
| `deploy/` | the pd and sidecar images, built and run by `bin/` and `lan/lobby.sh` on test boxes | `Dockerfile.auth` on a public host |

## the LAN stack

`lan/` stands up a private PLC + PDS behind mkcert TLS so the atproto
tier can be prototyped with no account on bsky.social and no traffic
leaving the LAN. two knobs reach into the services for it: `auth`'s
`plc_url`, and `FOJO_CA_BUNDLE`, an extra-trust-roots PEM every service
reads. see `lan/README.md`.

## building

```
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

CI (`.github/workflows/ci.yml`) runs only on `workflow_dispatch`. nothing
builds on push. its `lan` job is `lan/ci.sh`: the LAN stack end to end on
a linux runner, no ROM (not run on a runner yet). a release build is the
same workflow with `release` ticked;
the pd release pulls the helper binary from that run, pinned in fojo-net's
`tools/release.config.json`.

## the pass

a ticket lasts ten minutes because anyone holding a copy is that player.
signing in before every session is the price, and it is too high. so
`fojo-helper login` also makes a key pair on the player's machine (the
device key) and sends auth the public half; auth signs a **pass** naming
the DID and that key, good for `pass_ttl_days` (30). both land in
`pass.json`, mode 0600, next to `ticket.json`.

at a join pd signs the server's own challenge (the nonce and server id it
already sends for the captain key) with the device key and puts
`<pass>~<proof>` where a ticket would go. the sidecar checks, offline:
auth signed the pass and it is in date; its key is not in `revoked.list`;
the proof is that key's signature over this server's challenge. the pass
crosses the wire in the clear and that is fine: a copy of it, or of the
whole join, opens nothing, because the next join gets another nonce and
another server has another id.

- the player signs in about once a month. `fojo-helper pass` says until
  when, and prints the device key's public half.
- losing the machine: the operator adds that public half to
  `revoked.list`. `fojo-helper logout` deletes the key, so the next
  sign-in on a machine makes a new one.
- what it does not cover: someone who can read `pass.json` is that player
  until the pass runs out or the key is revoked. it is a file, not a
  keychain entry.
- tickets still work everywhere a pass does. a pd too old to send its
  challenge in the `join` event gets passes refused, not waved through.

## signing in from the game

nobody should need a terminal to sign in. pd starts the helper itself
(`fojo-helper login --code`, the one beside the game or `Net.Helper`) when a
player picks Sign In or presses Connect on a server that wants it, and
follows the `signin.json` the helper writes beside the ticket.

sign-in is by code, the way a TV does it: auth hands the helper a short
code (`POST /device/start`), the game shows it with auth's `/go` address
and a QR code of the same, the player opens that on any browser - a
phone - and signs in there, and the helper's poll (`POST /device/poll`)
collects the ticket and the pass. no browser has to open on the machine
the game is on, so a Steam Deck in game mode works; "open a browser on
this computer" is one button for when it does.

- pd still speaks no HTTP and sees no password. nothing a server sends
  can start the helper or choose where it points: the address is
  `Net.Auth` in pd.ini or the one the helper remembers (`account.json`),
  and the helper refuses to show a link that is not that auth's own.
- the trade of every code flow: a person can be talked into typing a
  code from someone else's screen, which signs *that* screen in as them.
  the code lasts ten minutes, wrong ones are throttled, and `/go` says
  to stop unless the code is on your own game.
- the pass is still bound to the device key that asked for the code, so
  a poll answer read off the network signs nobody in.
- pending codes live in auth's memory only; a restart forgets them.

## hosting from the game

a player hosting with "Sign-in required" on the Host tab has no sidecar
beside them, so pd starts the helper for that too, as an argv, never a
shell:

    fojo-helper --data-dir <ticket's folder> verify --api <$S/api.json> [--auth <Net.Auth>]

stdout and stderr go to `verify.log` in that folder. it subscribes on the
intercom, renews the lease every 20 s, and answers each `join` with the
sidecar's own check (`pdseam::verdict`, the same code), so a host says
exactly what a dedicated server would. pd stops it with SIGTERM at
disconnect and at game exit.

- auth's key comes from `<auth>/pubkey`, fetched at start (`--auth`, or
  the address the last sign-in used). auth down: it still subscribes, and
  each join is denied with "host cannot reach its sign-in service" while
  it keeps trying, instead of timing out.
- no revoked list: that is an operator's file on an operator's box. a
  pass is checked for auth's signature, its dates and its proof.
- it never says `owns-uuid`, same as the sidecar.
- POSIX only, like `login` and `servers`.

## the build store

`fojo-helper builds` keeps every fojo build this machine has side by side
in `<data dir>/builds/`, so playing on someone's server never costs you
the build you had. what a build is, and its id, come from fojo-net's
`tools/ci/dossier.py`: the id is the sha256 of the build's `manifest.json`.

    fojo-helper builds fetch <id> --index <address or path> [--channel stable|test]
    fojo-helper builds list
    fojo-helper builds check <id>
    fojo-helper builds current [<id>]
    fojo-helper builds run <current|id> [--savedir <dir>] [--modlist <name>] [--check] [-- <pd args>]
    fojo-helper builds pin <id>        (and unpin)
    fojo-helper builds dev add <path> [--label <l>]   (and dev remove <path>)
    fojo-helper builds gc [--dry-run]

`fetch` wants the whole 64-digit id. the rest take what `list` shows, or
any front part that only one build has.

- a fetch checks, in order: the index's signature, the platform, the
  archive's size and sha256, every file against the manifest, the
  manifest's signature, the id. all of it under `builds/.partial/`; the
  build lands in one rename or not at all. a fetch that is killed can
  leave a folder in `.partial/`, which is safe to delete.
- stable and test have a key each, built in
  (`crates/helper/src/builds/dossier.rs`). **both are empty until the keys
  are made**, and every fetch is refused until then. no flag or variable
  sets one.
- nothing is removed unless `gc` is run, and `gc` keeps pinned builds,
  `current` and dev trees. with no `current` set it keeps only the pins.
- only `builds current <id>` moves `current`.
- `fojo-helper window` opens the launcher (egui, pad first). it plays the
  current build the way `run current` does, and stays pd's parent: if the
  window closes during a game, the helper waits for the game. it keeps
  `launcher.json` in the data dir (advanced switch, chosen save folder and
  modlist). its words are all in `crates/helper/src/window/copy.rs`.
- `run` starts the build's `pd.<arch>` (`.exe` on windows) and stays its
  parent: SIGTERM and SIGHUP sent to the helper go on to pd, and the helper
  leaves with pd's status. it refuses a build for another platform. pd gets
  `--savedir`, by default the folder pd picks when given none
  (`SDL_GetPrefPath("", "perfectdark-friends-of-joanna-v0.4")`), and runs in
  it; a `--savedir` or `--portable` after `--` wins. only the manifest is
  checked unless `--check` is given.
- saves and pd.ini are not in here. every build shares the one copy.
- `list` gets a build's channel from whichever key signed its manifest,
  because the manifest leaves it out: promoting a build keeps its id.
- stored files are read-only, and `check` counts any extra file as a
  difference, a `.DS_Store` included.

## with the game in the loop

`e2e/run.sh` puts a real pd dedicated server, the real sidecar and signed
test tickets together on loopback and checks the seam from both sides: a
join with no ticket, an expired one and a forged one are each denied with
their reason; a good one is admitted as its DID; a join with only a pass
and its key is admitted, and a stolen, a revoked and an expired pass are
each refused; a player at the game's own menus with nothing on file gets
the code, and joins once a stand-in helper leaves the pass; the standing
list reaches
the game and follows the directory without a rejoin; and, on a pd that has
captain rights, what a standing captain may and may not do. it needs a pd
build and a basedir with a ROM (`PD_BIN`, `PD_BASEDIR`), so hosted CI
cannot run it: run it by hand, or as the workflow's opt-in `e2e` job on a
self-hosted runner. without the two variables it exits 77, skipped.

## deploy

one box, N lobbies. each lobby is a pd dedicated server plus its sidecar in
one network namespace (the intercom is loopback-only), sharing one volume at
`/save` (pd.ini, api.json, pd.log and its forever-logs, the standing file,
saves, the playlist). only the game's UDP port is published. the ROM stays
in the basedir on the box, mounted read-only at `/data`; it is never in an
image.

`deploy/compose.yaml` ships two example lobbies, a Team Missions one
(`--team 0 --team-roles c,b,c,c,c --team-wait 1`, port 27100) and a Combat
Simulator one (kai's playlist server, `--playlist /save/server_playlist.ini`,
port 27110). copy a pair to add a lobby: new names, port, volume and
`SIDECAR_INSTANCE`.

on the box, with the fojo-net tree rsync'd there (its `tools/deploy push`
does that, leaving build dirs and saves behind):

```
mkdir -p deploy/secrets                       # mounted read-only; gitignored, so make it
# the box keeps both trees under /srv/fojo (fojo-sock, fojo-net), owned by
# the operator; /srv/fojo/basedir is a link to fojo-net/basedir, which is
# where compose.yaml looks when PD_BASEDIR is unset
deploy/build-pd.sh /srv/fojo/fojo-net         # fojo/pd:dev, the plain cmake build
podman compose -f deploy/compose.yaml build   # the sidecar image
podman compose -f deploy/compose.yaml up -d team-pd team-sidecar
podman attach fojo-team-pd                    # the server console (--console); ^P^Q to leave
podman logs -f fojo-team-pd                   # the transcript
```

`deploy/Dockerfile.pd` is multi-stage: a bookworm build stage running the
same two cmake commands `tools/deploy` runs, and a bookworm-slim run stage
with xvfb + mesa's llvmpipe + SDL2 and the binary. the entrypoint
(`deploy/entrypoint-pd.sh`) starts Xvfb and `exec`s pd as pid 1, so
`podman stop` is a SIGTERM to pd's own handler. the server renders for
real under xvfb until kai's headless tick is ported, so budget one
software-GL core per lobby.

`build-pd.sh` copies the entrypoint into the fojo-net context as
`.fojo-entrypoint.sh` so the Dockerfile has one context and no heredocs;
`deploy/pd.dockerignore` (podman `--ignorefile`) keeps `.git`, build dirs,
saves and roms out of the context.

the test boxes run these images through `bin/` (`fojo-up`, `fojo-rebuild`,
`fojo-lobbies`) and `lan/lobby.sh` rather than by hand. this directory is
meant to replace fojo-net's older `tools/deploy` (rsync + build + tmux).

secrets (the auth signing key, anything with a token) live in deploy
config and `deploy/secrets/`, which is gitignored. never in this repo.
