# design

what is in this repo and how a game's services use it. the game it was
written for is Friends of Joanna; how that one is wired up (the intercom,
the sidecar, `fojo-helper`, the lobbies) is in
[fojo-seam](https://github.com/cylonicboom/fojo-seam)'s `docs/design.md`.

## the rule

a game implements each feature once, keyed on opaque principal strings, and
reads at a seam made of **files on disk** and whatever local channel it
offers. services fill that seam. the test for every design: stop the
services and the server keeps sailing on whatever the files last said.

nothing here needs a game to parse a DID, resolve a handle or speak HTTP,
and nothing here talks to a game. how a ticket reaches the checker and how
the answer gets back is the game's side, in its own repo.

principals a game compares byte-for-byte:

```
account:did:plc:…    set only by a verdict from the game's checker
pk:<base64>          an ed25519 public key the client proved on join
uuid:<v7>            an identifier, never a credential; refused in standing lists
```

## crates

| crate | binary | runs where | does |
|---|---|---|---|
| `listing` | — | — | the server list as data: the entry shape, when a row counts as up or stale, who signed its build (from index ids the caller verified; no key lives here), the filters, the row JSON. no network, files or clock, so it also builds for `wasm32-unknown-unknown` (ci builds it there) |
| `sockcore` | — | — | what any game's services share: principals and `servers.json` (re-exported from `listing`), the standing file, tickets, passes, the wire prefixes they carry, the verdict check |
| `auth` | `auth` | one, on the operator's HTTPS host | the atproto OAuth flow; issues tickets and passes; serves its public key |

the rest of the tree:

| path | what |
|---|---|
| `lexicons/` | the atproto record schemas (`institute.baeddel.net.server`, `.captains`, `.build`) |
| `lan/` | a private PLC + PDS, auth and the directory, for running sign-in with nothing on bsky.social. see "the LAN stack" |
| `deploy/Dockerfile.auth` | the auth image |

atproto is the only identity provider.

## the wire

a ticket and a pass each start with a prefix, and a pass's proof is signed
over a tag. `sockcore::Wire` carries the three. `Wire::FOJO` is the default
(`fojo1`, `fojop1`, `fojo-pass-proof-v1`), because Friends of Joanna's
shipped game checks those in C; `auth.toml` can name others
(`ticket_prefix`, `pass_prefix`, `pass_proof_tag`). whatever checks a
ticket or pass must use the same three, and changing them breaks every pass
already issued.

## the ticket and the pass

a ticket is a signed claim that auth saw this DID sign in. it lasts ten
minutes because anyone holding a copy is that player. signing in before
every session is the price, and it is too high. so the client also makes a
key pair on the player's machine (the device key) and sends auth the public
half; auth signs a **pass** naming the DID and that key, good for
`pass_ttl_days` (30).

at a join the game signs the server's own challenge (a nonce and the server
id) with the device key and sends `<pass>~<proof>` where a ticket would go.
`sockcore::verdict::check` answers, offline: auth signed the pass and it is
in date; its key is not in the revoked list; the proof is that key's
signature over this server's challenge. the pass crosses the wire in the
clear and that is fine: a copy of it, or of the whole join, opens nothing,
because the next join gets another nonce and another server has another id.

- what it does not cover: someone who can read the pass and its key is that
  player until the pass runs out or the key is revoked.
- tickets still work everywhere a pass does.

## signing in

two ways into auth, both ending in a ticket and, when the client named a
device key, a pass:

- the browser on the same machine: `/login` runs the OAuth flow (PAR, PKCE,
  DPoP) and `/callback` hands the ticket to the client's loopback listener.
- by code, the way a TV does it: `POST /device/start` gives the client a
  short code, the player opens auth's `/go` address on any browser and
  signs in there, and the client's poll (`POST /device/poll`) collects the
  ticket and the pass.

the trade of every code flow: a person can be talked into typing a code
from someone else's screen, which signs *that* screen in as them. the code
lasts ten minutes, wrong ones are throttled, and `/go` says to stop unless
the code is on your own game. the pass is still bound to the device key
that asked for the code, so a poll answer read off the network signs nobody
in. pending codes live in auth's memory only; a restart forgets them.

`crates/auth/README.md` has the routes and the configuration.

## status

in public testing. `cargo test --workspace` runs about 80 tests across the
crates, with no network and no game.

| piece | verified how | not verified |
|---|---|---|
| `listing` | unit tests; a wasm32 build | a face drawing whole rows: fojo-helper's window takes the signing mark and the build filter from `rows` and still draws its own; nothing writes the `beat_at` it reads |
| `sockcore` | unit tests; the pass's fixed vector is shared with the game's C | |
| `auth` | unit tests; `/login` through PAR ran live against bsky.social; the whole flow through `/callback` to a ticket against the `lan/` stack (headless browser, private CA, handle login via well-known, production `client_id` doc fetch) | the same flow against bsky.social (needs a human and a public host); `Dockerfile.auth` on a public host |

## the LAN stack

`lan/` stands up a private PLC + PDS behind mkcert TLS so sign-in can be
prototyped with no account on bsky.social and no traffic leaving the LAN.
two knobs reach into the services for it: `auth`'s `plc_url`, and
`SOCK_CA_BUNDLE` (`FOJO_CA_BUNDLE`, its first name, still works), an
extra-trust-roots PEM every service reads. see `lan/README.md`.

## building

```
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

CI (`.github/workflows/ci.yml`) runs only on `workflow_dispatch`. nothing
builds on push. its `lan` job is `lan/ci.sh`: the LAN stack up, `check.sh`,
down, on a linux runner (not run on a runner yet). a release build is the
same workflow with `release` ticked.

secrets (the auth signing key, anything with a token) never go in this
repo.
