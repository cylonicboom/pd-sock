# pd-sock

netplay services for [Friends of Joanna](https://cylonicboom.itch.io/friends-of-joanna):
bluesky sign-in, the server list, and a sidecar for dedicated servers.

the game is [pd-friends-of-joanna](https://github.com/cylonicboom/pd-friends-of-joanna).
you don't need anything from here to play it. joining by address works
with no account, and the game ships `fojo-helper` for when you want to
sign in.

this is in public testing. config and file formats will still move around.

## what's in here

- `auth`: bluesky oauth. hands out signed tickets and passes
- `sidecar`: runs next to a dedicated pd. keeps its captain list in sync
  with the server list and checks who's signing in
- `fojo-helper`: runs on the player's machine. signs in, keeps the pass,
  fetches the server list. it also checks joins when you host from the game,
  and keeps every fojo build you've had side by side (`fojo-helper builds`)
- `sockcore`, `listing`: shared types with no game in them. `listing`
  builds for wasm too
- `pdseam`: how the services reach pd: its intercom, its log, its joins
- `lan/`: a private plc + pds, so sign-in can be tested without bsky.social
- `deploy/`, `bin/`: containers and scripts for running lobbies
- `e2e/`: a real pd server against the real sidecar. needs a ROM

## how it talks to pd

pd doesn't speak http and doesn't know what a DID is. it reads a few files
(the captain list, the server list, its own log) and talks to the sidecar
over a loopback udp port. if the sidecar goes down the server keeps
running on whatever the files last said.

the long version, with the pass and the sign-in flow, is in
[docs/design.md](docs/design.md).

## building

```
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

ci only runs when you start it by hand.

## running a server

`deploy/compose.yaml` runs pd and its sidecar as a pair, one pair per
lobby. the ROM stays on your box and gets mounted read-only. no image
here has game data in it. setup is in [docs/design.md](docs/design.md#deploy).

secrets go in `deploy/secrets/`, which is gitignored.

## license

MIT. Perfect Dark belongs to Rare and Microsoft. bring your own ROM.
