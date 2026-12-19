# pd-sock

netplay services with no game in them: bluesky sign-in, signed tickets and
passes, and the server list.

they were written for [Friends of Joanna](https://cylonicboom.itch.io/friends-of-joanna)
and that is still who uses them. everything that knows the game (the
sidecar for dedicated servers, `fojo-helper`, the lobbies' containers and
scripts) is in [fojo-seam](https://github.com/cylonicboom/fojo-seam), which
was cut from this repo and pins it by rev.

this is in public testing. config and file formats will still move around.

## what's in here

- `auth`: bluesky oauth. hands out signed tickets and passes
- `sockcore`: shared types with no game in them: principals, tickets,
  passes, the standing file, the check a server makes at its door
- `listing`: the server list as data. builds for wasm too
- `lexicons/`: the atproto record schemas for the server list
- `lan/`: a private plc + pds, so sign-in can be tested without bsky.social
- `deploy/Dockerfile.auth`: the auth image

## how a game uses it

a game implements each feature once, keyed on opaque principal strings, and
reads at a seam made of files on disk and whatever local channel it offers.
its own services fill that seam with what is in `sockcore`. the game never
speaks http and never needs to know what a DID is.

the long version, with the pass and the sign-in flow, is in
[docs/design.md](docs/design.md). how Friends of Joanna does it is in
fojo-seam's `docs/design.md`.

## building

```
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

ci only runs when you start it by hand.

## license

MIT.
