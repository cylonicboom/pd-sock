# lan

a LAN-only atproto stack to prototype the atproto tier against: one PLC,
one PDS, a TLS front, and the seed accounts. nothing in it reaches
plc.directory or bsky.social, and nothing in the rest of this repo knows
it exists beyond two knobs (`plc_url`, `FOJO_CA_BUNDLE`).

```
up.sh ──┬── caddy :443  pds.fojo.lan ─▶ :2583  @atproto/pds (dev mode, sqlite)
        │              plc.fojo.lan ─▶ :2582  @did-plc/server (memory, snapshotted to plc.json)
        │              auth.fojo.lan ─▶ :8787  auth (not started here)
        │              *.fojo.lan   ─▶ :2583  handles: /.well-known/atproto-did
        └── node stack.mjs    boots both, seeds seed.json, writes data/accounts.json
```

## what it is

- the PDS is the real `@atproto/pds`, started through `@atproto/dev-env`'s
  `TestPds` with `hostname` set. anything but `localhost` makes it advertise
  `https://<hostname>` with no port — that single line in
  `packages/pds/src/config/config.ts` is why there is a TLS front at all.
- the PLC is `@did-plc/server`'s in-memory database. `stack.mjs` wraps its
  one write path and snapshots `contents` to `data/plc.json`, reloading it
  on boot, so DIDs survive restarts. (the stock dev-env loses them; a PDS
  whose accounts the PLC has forgotten is a PDS nobody can log in to.)
- `seed.json` lists accounts to create on first boot: six players named
  for the friends (joanna, velvet, mikado, poplin, calico, willow, password
  `<name>-pass`) and `ops`, the operator account. (the 2026-10-29 record
  below predates the rename and says alice and bob.) the result, with
  DIDs, lands in `data/accounts.json`; `servers.json` and standing lists
  for the LAN are written from that file, never by hand.
- certs are mkcert's: one cert for `fojo.lan`, `*.fojo.lan`, localhost.
  x.509 wildcards are one level deep, so handles are `name.fojo.lan`, not
  `name.pds.fojo.lan`.

## on the box that runs it

needs node ≥ 22, [mkcert](https://github.com/FiloSottile/mkcert),
[caddy](https://caddyserver.com), and :443 (root, or once:
`sudo setcap cap_net_bind_service=+ep "$(command -v caddy)"`).

```
cd lan && ./up.sh                # LAN_DOMAIN=fojo.lan LAN_DATA=./data by default
```

`up.sh` runs `mkcert -install` (the box trusts its own CA), mints the cert,
starts caddy and the stack, and tails `data/stack.log`. ctrl-c stops both.

the box also has to resolve its own names: add to `/etc/hosts`

```
127.0.0.1  pds.fojo.lan plc.fojo.lan auth.fojo.lan joanna.fojo.lan velvet.fojo.lan mikado.fojo.lan poplin.fojo.lan calico.fojo.lan willow.fojo.lan ops.fojo.lan
```

(one entry per seeded handle; or run dnsmasq with `address=/fojo.lan/<ip>`
and skip the per-handle lines.)

## on every other box on the LAN

1. `/etc/hosts`: the same names, pointing at the stack box's LAN ip.
2. trust the CA: copy `$(mkcert -CAROOT)/rootCA.pem` over. for browsers
   and system tools, `mkcert -install` there with the file in its CAROOT,
   or import it by hand. the fojo services don't need the system store:
3. `FOJO_CA_BUNDLE=/path/to/rootCA.pem` in the environment of `auth`,
   `sidecar` and `fojo-helper`. it is additive (public roots stay) and
   does nothing when unset.
4. node processes that talk to the stack (a bot on the firehose, say):
   `NODE_EXTRA_CA_CERTS=/path/to/rootCA.pem`.

## auth against it

```
FOJO_CA_BUNDLE=$(mkcert -CAROOT)/rootCA.pem \
AUTH_PUBLIC_URL=https://auth.fojo.lan AUTH_PLC_URL=https://plc.fojo.lan \
auth serve
open 'https://auth.fojo.lan/login?handle=joanna.fojo.lan&port=4444'
```

`AUTH_PUBLIC_URL` is https (a real client, not the loopback dev client),
so the PDS fetches `https://auth.fojo.lan/oauth-client-metadata.json`
during PAR; `up.sh` sets `NODE_EXTRA_CA_CERTS` on the stack so it can.
handle login works because `*.fojo.lan` lands on the PDS, which answers
`/.well-known/atproto-did` for handles it hosts — the DNS TXT step fails
and atrium falls through to the well-known. DID login works regardless.

## in podman, on one machine

for when the LAN is somewhere else. `compose.yaml` runs the same stack as
one box: caddy, the PLC + PDS and `auth` share a network namespace, so the
Caddyfile and `stack.mjs` are the ones above, unchanged. the box sits on a
podman network named `fojo-lan` under every name it answers to; anything
else joins that network and finds it by name. the Mac is the player's
machine and reaches it through the published :443.

```
cd lan && mkdir -p certs && podman compose up -d --build
podman compose logs -f stack           # "ready." once the accounts are seeded
```

needs podman and a compose provider (`podman-compose` or `docker-compose`);
no node, mkcert or caddy on the Mac. `box-entry.sh` mints the CA with
openssl on first boot and leaves it at `certs/rootCA.pem`, under mkcert's
file names, so the `FOJO_CA_BUNDLE` instructions above apply as written.
the first `up` builds `auth` (a full cargo release build) and runs `npm ci`
in a volume (about two minutes each here); later `up`s take seconds.

on the Mac, once: the `/etc/hosts` line from above with `127.0.0.1`, and
for a browser, trust `certs/rootCA.pem` in the keychain (or click through
the warning on `auth.` and `pds.`). then

```
curl --cacert certs/rootCA.pem https://pds.fojo.lan/xrpc/_health
FOJO_CA_BUNDLE=$PWD/certs/rootCA.pem \
cargo run -p helper -- login --auth https://auth.fojo.lan --handle joanna.fojo.lan
```

`./check.sh` asks the box the same questions from both sides, the published
:443 and a second container on `fojo-lan`, and needs neither the hosts
line nor a trusted CA. run it first; it prints one line per check.

`./ci.sh` is the whole of it with nobody watching, and with no ROM: it
brings the box up, runs `check.sh`, signs joanna in with the real helper
and `tools/oauth-drive.cjs`, checks the saved ticket against
`https://auth.fojo.lan/pubkey` (the `ticket-verify` example in `sockcore`,
the same `Ticket::verify` the sidecar calls), runs the sidecar image's
`check` against the published directory from a second box on `fojo-lan`,
and takes the box down. it does need the hosts line, because the browser
is a real one; it prints the line and stops when it is missing. a box that
was already up is used and left up. `PODMAN=docker ./ci.sh` is what the
`lan` job in `.github/workflows/ci.yml` runs (by hand, like the rest).

seeded accounts and their DIDs: `podman exec fojo-lan-stack cat /data/accounts.json`.
`podman compose down` keeps the volumes; `down -v` forgets every account.

three things podman does that are worth knowing here:

- the box goes down and up as a whole. recreating one service
  (`up --force-recreate auth`) takes `front` with it under podman-compose,
  and `stack` is left in a namespace nobody owns: `down`, then `up`.
  restarting a member (`podman restart fojo-lan-auth`) is fine.
- podman seeds every container's `/etc/hosts` from the host's. on a linux
  host that carries the `127.0.0.1 pds.fojo.lan …` line, any other
  container on that host resolves the box to itself. give those containers
  `--no-hosts` (check.sh does) so the network's dns answers. a Mac is not
  affected: containers there see the podman machine's hosts file.
- podman hands containers the host's `HTTPS_PROXY`. if the shell that runs
  `up` has one set, `npm ci` and `auth` will try to use it.

### rootless, and other ports

rootless podman on a linux host cannot publish a port below 1024, and the
box wants :443. two ways through, both run (see "verified"):

- another port: `LAN_HTTPS_PORT=8443 podman compose up -d`. caddy then
  answers on :8443 as well as :443 inside the box, :8443 is the one
  published, and the PDS and `auth` write it into every url they hand out
  (`https://pds.fojo.lan:8443`). use the same variable for
  `./check.sh`, and give the helper `--auth https://auth.fojo.lan:8443`.
- keep :443: `sysctl net.ipv4.ip_unprivileged_port_start=443` on the host
  (root, once), and nothing else changes.

on a Mac the published port is opened by the podman machine, not by this
rule; if `up` refuses :443 there, `podman machine set --rootful` (stop it
first) or the other-port route both apply.

what a port other than 443 costs:

- the port is part of the PDS's name, and that name is written into every
  account's DID document. a box that has run on one port cannot be moved to
  another: `podman compose down -v` and start again.
- handle resolution has no way to name a port, which is why :443 keeps
  answering inside the box and on `fojo-lan`. something on the host itself
  that resolves `joanna.fojo.lan` the spec's way will ask the host's :443
  and find nothing; use the DID there, or run it in a container.
- the PDS's own service DID comes out as `did:web:pds.fojo.lan:8443`, with
  a bare colon where did:web wants `%3A`. nothing in the sign-in flow reads
  it; something stricter might.

`up.sh` takes the same `LAN_HTTPS_PORT` (not run that way yet).

## with a real certificate (a phone, a deck, a tailnet)

the stack's own CA is trusted by whatever you tell to trust it. a phone
scanning the game's sign-in code is not one of those things without an
afternoon of profiles. `realcert.sh` gets one wildcard certificate from
Let's Encrypt for a domain you own instead, proving control through DNS, so
no name here ever has to be reachable from the internet.

once, at the DNS host: an A record `*.<domain>` pointing at this box as the
other machines reach it (on a tailnet, `tailscale ip -4`). then:

```
cd lan
podman compose down                       # the fojo.lan box, if it is up; its volumes stay
LAN_DOMAIN=lan.example.org LEGO_EMAIL=you@example.org \
  PORKBUN_API_KEY=... PORKBUN_SECRET_API_KEY=... LEGO_STAGING=1 ./realcert.sh   # dry run
# the same without LEGO_STAGING=1: the real one, into certs/
LAN_DOMAIN=lan.example.org podman compose -p fojo-real up -d --build
LAN_DOMAIN=lan.example.org ./lobby.sh up
```

- `-p fojo-real` gives the box its own volumes: a PDS's accounts belong to
  the hostname they were made under, so the fojo.lan ones cannot move.
  `seed.json` is read as written for fojo.lan and its names move with
  `LAN_DOMAIN`: the player is `joanna.lan.example.org`, same password.
- nothing needs `/etc/hosts`, `FOJO_CA_BUNDLE` or `Net.CaBundle`: the names
  resolve everywhere the A record is visible and everything trusts them.
  `certs/rootCA.pem` is still there (the issuer's certificate) because
  three places are pointed at it; `certs/PUBLIC` says which kind this is.
- the stack's own CA is kept in `certs/own-ca/`. to go back: move those
  files up, remove `certs/PUBLIC`, and bring the fojo.lan box up as before.
- a certificate lasts 90 days. running `realcert.sh` again renews it once
  under 30 are left; then `podman restart fojo-lan-front`.
- the wildcard name shows up in certificate transparency logs. the names
  under it do not.

written 2026-12-02 and **not run**: it needs a domain, its DNS keys and a
tailnet, none of which a session has. `stack.mjs`'s renaming was checked by
hand; the lego call is v4's documented one, pinned.

## the directory, and a lobby on the LAN

`stack.mjs` writes `servers.json` from `servers.seed.json` on every boot:
a standing entry that is a seeded handle becomes `account:<its did>`, so
nobody types a DID. caddy serves it at
`https://auth.fojo.lan/fojo/servers.json`, the LAN's stand-in for
`baeddel.institute/fojo/servers.json`. one server is listed, `lan-team`,
with joanna as its standing captain.

`lobby.sh up` starts that server: the Team Missions lobby from
`deploy/compose.yaml` with `deploy/compose.lan.yaml` over it, which puts pd
and its sidecar on `fojo-lan` as `lobby.fojo.lan`, points the sidecar at
the LAN's directory and CA, and turns `--verify required` on. it pins
`auth`'s key into `deploy/secrets/auth.pub` first, and builds the pd image
from `$FOJO_NET` (default `../fojo-net`) if there is none. the ROM stays in
`$FOJO_NET/basedir/data`, mounted read-only.

```
./lobby.sh up
./lobby.sh logs                      # the sidecar; verdicts land here
# a client, from the fojo-net checkout, with a fresh ticket (they last 10 minutes):
pd --connect 127.0.0.1:27100 --ticket "$(cargo run -q -p helper -- ticket --path)"
# or sign in once and let the pass carry it for a month: point pd at the
# helper's folder (pd.ini [Net] TicketFile=<helper dir>/ticket.json; it
# finds pass.json beside it) and join with no --ticket at all
```

## discovery: the server records and the bot

every server in `servers.seed.json` is also written, on every boot, as two
records in `ops`' repo, both keyed by the server's name
(`lexicons/institute/baeddel/net/`, NSIDs ruled 2026-12-03):

- `institute.baeddel.net.server`, the open base any port writes: host,
  port, `game` (`pd`, `ge`), `client` (`fojo`, `pd-port`, `pdz`, `midas`),
  `proto` (comparable only within one client). a base record without game
  and client is not listed. a seed entry that names neither is fojo's own:
  `pd` / `fojo`.
- `institute.baeddel.net.captains`, optional: the standing list, the
  current captain. any port may write it; the schema stays Catherine's.

a server that left the seed takes both records with it. this is what a
server will write for itself; here `stack.mjs` does it so nobody types
one. once servers outside this stack publish, renaming either strands
theirs.

`discovery.mjs` (the `discovery` container) finds those records:

- **backfill**, on start and every hour: which repos hold the collection,
  then `listRecords` on each. a relay answers the first question with
  `listReposByCollection`; a single PDS does not have it (it answers 401),
  so the bot lists every repo the PDS hosts instead.
- **live**: `subscribeRepos` on the PDS, filtered to the collection,
  resuming from the cursor in `data/discovery.json`. commits are checked
  against each repo's key from the PLC.

and writes what it found two ways:

- `https://auth.fojo.lan/fojo/discovered.json`: servers.json's shape, the
  two records joined on their key, plus `game`, `client`, `did`, `uri` and
  `seen_at` per entry, so `fojo-helper servers --url` reads it as is.
- an `app.bsky.graph.list` named "fojo servers" in `ops`' repo, one item
  per account with at least one server.

`stack.mjs` and `discovery.mjs` are copied into their containers when they
start, so `compose up -d` alone does not pick up a change to either: after
pulling one, `podman restart fojo-lan-stack fojo-lan-discovery`.

```
podman logs -f fojo-lan-discovery
curl --cacert certs/rootCA.pem https://auth.fojo.lan/fojo/discovered.json
FOJO_CA_BUNDLE=$PWD/certs/rootCA.pem cargo run -p helper -- servers \
  --url https://auth.fojo.lan/fojo/discovered.json
```

`check.sh` drives it: lan-team's standing list has to arrive from its
captains record; velvet announces a `pd-port` server of her own, which has
to show up with its client and put her on the list, then leave both when
she deletes it; a base record with no game or client must not be listed. it clears velvet's server records first, so do not keep real ones
there.

two things the identity library does that matter here:

- by default it only fetches public https on :443 (an SSRF guard), and it
  must, because every PDS url comes out of a DID document anyone can write.
  a LAN is all private addresses, so the container sets
  `DISCOVERY_PRIVATE_NET=1`. a bot facing the internet never does.
- the same guard refuses https on any port but 443. with
  `DISCOVERY_PRIVATE_NET=1` it is off, so the bot follows `LAN_HTTPS_PORT`
  here, but a public bot can only reach PDSes on 443.

servers.json stays: the sidecars still poll it for their standing lists,
and lobby.sh's directory is unchanged. on salmacis, relay + jetstream
(relay on sqlite) replace the PDS firehose as the bot's input; nothing
else in it changes.

verified 2026-12-03 in a session, not in podman: `stack.mjs` and the bot
under node 22 behind a throwaway TLS front on :443 standing in for caddy,
names in /etc/hosts. backfill, create / update / delete on the firehose,
the list following, a restart that missed a create, and the check.sh
block above under dash and `bash --posix`, on the lockfile's versions
(@atproto/sync 0.4.20, identity 0.5.20, fetch-node 0.4.3, pds 0.5.52)
and on newer ones. **not yet run in `compose.yaml` on the Mac.**

## verified (2026-10-29, in the container, all three names on 127.0.0.1)

- boot, seed three accounts, kill, boot: `plc: 3 dids from plc.json`, the
  DID docs resolve, `createSession` logs alice in.
- `https://pds.fojo.lan/.well-known/oauth-authorization-server` issuer
  `https://pds.fojo.lan`; `https://plc.fojo.lan/<did>` service endpoint
  `https://pds.fojo.lan`; `https://alice.fojo.lan/.well-known/atproto-did`
  → alice's DID.
- `auth serve` with the three env above: `/login?handle=alice.fojo.lan`
  → 303 to `https://pds.fojo.lan/oauth/authorize?…request_uri=urn:…`
  (resolve, PLC, AS metadata, PAR, all over the private CA).
- the consent page driven headless (`tools/oauth-drive.cjs`): password,
  accept, → `http://127.0.0.1:4444/ticket?ticket=fojo1.…&state=…`, auth
  logs `ticket issued did=did:plc:… handle=alice.fojo.lan`. first time
  `/callback` has run anywhere.

## verified (2026-12-01, `compose.yaml`, x86_64, one host)

run from nothing under podman 4.9.3 with podman-compose 1.0.6 (the pair
the dedicated box has), rootful and rootless, and under docker 29 compose.

- up: CA and cert minted, `npm ci`, three accounts seeded, `ready.`;
  `restart` reloads `plc: 3 dids from /data/plc.json`; `down` then `up`
  comes back in seconds with the same accounts and the same auth key.
- `./check.sh` all ok: from the host through the published :443, and from
  a second container on `fojo-lan` where the names resolve by network
  alias. it fails, and exits 1, with `auth` stopped.
- the whole sign-in with the real helper outside the box:
  `fojo-helper login --no-browser` on the host, the consent page driven by
  `tools/oauth-drive.cjs` (`URL=`, `CHROME=`), `ticket issued` in auth's
  log, `ticket.json` saved.
- that ticket verifies with `sockcore::ticket::Ticket::verify` against the
  key a second box fetches from `https://auth.fojo.lan/pubkey`; one flipped
  payload character, a different key, and a clock an hour on are each
  refused.
- `deploy/Dockerfile.auth` and `deploy/Dockerfile.sidecar` build under
  podman, and `.containerignore` keeps `target/` and `_inbox/` out of the
  context.
- rootless (a plain user, same podman pair), both routes: on
  `LAN_HTTPS_PORT=8443`, check.sh all ok and the whole helper sign-in
  through to a ticket that verifies; on :443 after the sysctl, check.sh
  all ok. without either, podman refuses with `rootlessport cannot expose
  privileged port 443`.

the runs differed from the files here in one way, because that sandbox
intercepts TLS and has a loopback proxy: npm and cargo were handed an
extra CA (two lines added to each Dockerfile's build stage), and the proxy
variables were blanked inside the containers.

on the Mac (arm64, podman machine, rootless, :443 published without
`--rootful`): the images build as written, the box boots, and `./check.sh`
is all ok from both sides. with the hosts line in place, a person signed
in as joanna through `fojo-helper login` and a browser (Waterfox, both
certificate warnings clicked through) and landed on the helper's "Signed
in" page.

the directory and the sidecar half of the lobby (sandbox, rootless
podman): check.sh's `the directory lists lan-team` ok; the sidecar image on
`fojo-lan` with compose.lan.yaml's environment fetched the directory over
the LAN CA, found `lan-team`, loaded the pinned key and wrote
`standing.list` with joanna's `account:did:plc:…`.

the lobby with a pd in it, on the Mac (arm64, rootless podman): `lobby.sh
up` built the pd image and started the pair; a native client joined
`127.0.0.1:27100` with joanna's ticket, the mod handshake matched (nine
mods), the sidecar logged `verdict: Accept { did: "did:plc:…" } joinid=1`
with the DID from her ticket, and a Team Missions round was played through
and back to the lobby.

the verdicts, each way (2026-12-01, a linux arm64 pd built from fojo-net
`62b8f8ab2` as `--dedicated --verify required`, the real sidecar, headless
clients, all on loopback; tickets signed by a scratch key with the same
`sockcore` code `auth` uses, not by `auth`):

- no ticket: `Deny { reason: "no ticket" }`; the client logs `the server
  declined the join: no ticket` and disconnects.
- a ticket that expired two hours ago: `Deny { reason: "ticket expired" }`.
- a ticket signed by a key the server does not pin: `Deny { reason: "bad
  signature" }`.
- a good ticket for an account not on the standing list: accepted, and no
  captain line.
- a good ticket for the standing account: accepted, and pd's diary says
  `CAPTAIN standing Player 1 id=1 account:did:plc:…`.

`ci.sh` (2026-12-01, the sandbox again, x86_64, docker 29 compose, root):
from no containers and fresh volumes, every line ok through the sign-in and
the ticket (first boot, `up after 110s`); from no build cache, every line
ok and exit 0, the sidecar image built there and its `check` reading
`lan-team` and joanna's `account:did:plc:…` off the directory. without the
hosts line it stops before starting anything, prints the line, exits 1. a
failed image pull came out as one `FAIL` and exit 1, and the box still
went down. against a box that was already up:
all ok, box left up. the sandbox differences are the ones above, plus the
base images coming from a mirror (docker hub was rate-limiting). the
`.dockerignore` link exists because of this run: docker does not read
`.containerignore`, and sent 3.6 GB of `target/` as context without it
(2.5 MB with).

the sidecar's verdicts without pd (`crates/sidecar/tests/verdict_wire.rs`,
same day, linux x86_64): the built binary against a stub that plays pd's
side of the intercom gives the same four lines the real pd got above, finds
a pd that starts late or restarts on a new port and token, and with
`verify = off` never subscribes.

not verified: `ci.sh` on a github runner, under podman, on a Mac, or with
`LAN_HTTPS_PORT`; `verdict_wire.rs` on macOS or windows; a standing captain
using the rights in play (set stage, kick);
`up.sh` with `LAN_HTTPS_PORT`; two physical boxes (every
test above ran on one host);
salmacis itself; `/.well-known/did.json` for the PDS's own `did:web` is
not served by `@atproto/pds` 0.4.x — nothing in our flow needs it.

## not here

jetstream, and a relay. the discovery bot reads the PDS's own firehose
(see "discovery" above); relay + jetstream are for salmacis.
