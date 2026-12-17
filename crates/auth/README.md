# auth

The one fojo service that talks to an identity provider. Identity is
atproto (Bluesky) only, so there is exactly one flow: a player's browser
does the atproto OAuth dance against their own PDS, auth learns their DID
(and handle), signs a short-lived `sockcore::ticket`, and hands it to the
helper on the player's machine. Game servers verify tickets offline
against auth's public key. Nothing on a game box ever talks to a PDS.

auth keeps no database and no refresh tokens. The OAuth session atrium
creates is deleted the instant the DID is known; the only durable thing
is the ed25519 signing key on disk.

## Routes

| route | what |
| --- | --- |
| `GET /oauth-client-metadata.json` | the atproto client metadata document. Its URL *is* the `client_id`. |
| `GET /login?handle=<handle-or-did>&port=<n>[&state=<s>]` | resolves the account, pushes the authorization request (PAR, PKCE S256, DPoP) and redirects the browser to the authorization server. `handle` may also be a `https://` PDS/entryway URL. `port` is where the player's helper listens on 127.0.0.1. |
| `GET /callback` | where the authorization server sends the browser back. Exchanges the code, checks the DID is the account the login asked for, issues the ticket. With a `port`: redirects to `http://127.0.0.1:<port>/ticket?ticket=<signed>&state=<s>`. Without: shows the ticket on a plain page. |
| `GET /pubkey` | auth's verifying key as PEM (`text/plain`). Sidecars fetch it once and pin it. |
| `GET /healthz` | `ok` |

Tickets are never written to the log.

## Commands

```
auth [--config auth.toml] serve          # the default
auth [--config auth.toml] keygen [--force]
auth [--config auth.toml] show-pubkey
```

`serve` creates the signing key (mode 0600) on first run if it is missing.

## Config

`auth.toml` (see `auth.example.toml`); every key overridable by
`AUTH_LISTEN`, `AUTH_PUBLIC_URL`, `AUTH_SIGNING_KEY`, `AUTH_TICKET_TTL_SECS`,
`AUTH_CLIENT_NAME`.

| key | default | |
| --- | --- | --- |
| `listen` | `127.0.0.1:8787` | bind address |
| `public_url` | `http://localhost:<listen port>` | the origin the world reaches this service at. **Must be `https://` in production.** |
| `signing_key` | `auth.key` | ed25519 PKCS#8 PEM |
| `ticket_ttl_secs` | `600` | ticket lifetime |
| `client_name` | `Friends of Joanna` | shown on the consent page |

## What the operator has to do

1. **DNS and HTTPS for `public_url`.** Point a hostname (say
   `auth.baeddel.institute`) at the box and terminate TLS in front of auth
   with a reverse proxy that forwards to `listen`. The hostname plus
   `/oauth-client-metadata.json` becomes the atproto `client_id`, and
   authorization servers fetch that document over HTTPS every time a
   player signs in. If the document is unreachable, nobody can sign in.
2. **Nothing to register with Bluesky.** atproto has no developer portal
   and no client secrets. Serving the metadata document at its own URL
   *is* the registration; any PDS that follows the spec will accept it.
   auth is a public client (`token_endpoint_auth_method: none`), so there
   is no JWKS to publish either. If that ever changes (confidential
   client), atrium can serve a `jwks` and auth would need a `/jwks.json`
   route and a P-256 key; not needed for learning a DID.
3. **Keep `signing_key` safe and stable.** Every sidecar pins the matching
   public key. Rotating it (`auth keygen --force`) means every sidecar
   must refetch `/pubkey` before any new ticket verifies.
4. **Outbound access.** auth needs HTTPS to `plc.directory`, to players'
   PDS hosts and authorization servers, and DNS TXT lookups for handle
   resolution (`_atproto.<handle>`; falls back to
   `https://<handle>/.well-known/atproto-did`).

## Dev mode: the loopback client

With `public_url = "http://localhost:8787"` (the default when nothing is
configured) auth uses the atproto *loopback development client*:
`client_id` becomes
`http://localhost?redirect_uri=http%3A%2F%2F127.0.0.1%3A8787%2Fcallback&scope=atproto`
and the redirect goes to `http://127.0.0.1:8787/callback`. No public
hostname, no TLS, no metadata document is fetched; the authorization
server synthesises the registration from the `client_id` query string.
The spec requires the redirect host to be an IP literal (`127.0.0.1`, not
`localhost`), which is why the two URLs differ. Real PDSs (bsky.social
among them) accept loopback clients, so the full flow can be exercised
from a laptop:

```
cargo run -p auth -- serve
open 'http://localhost:8787/login?handle=you.bsky.social&port=4444'
```

Plain `http://` is refused for any host other than `localhost` /
`127.0.0.1` / `[::1]`.

## Identity checks

atrium verifies that the `sub` in the token response belongs to the
authorization server that issued it. auth additionally checks, as the spec
requires, that the DID is the account the login started for: a DID login
must come back as that DID; a handle login must come back as the DID that
handle resolves to. A mismatch is a 403 and no ticket. The handle put in
the ticket is display-only and is included only when it resolves back to
the DID.

## Implementation notes

- Built on `atrium-oauth` 0.2.0 (`default-features = false`, with our own
  `atrium_xrpc::HttpClient` over the workspace's rustls `reqwest`),
  `atrium-identity` 0.2.0 for DID and handle resolution, `hickory-resolver`
  0.24 for the TXT lookups, `axum` 0.8.
- atrium 0.2.0 has two `todo!()`s on its error paths (an authorization
  server without PAR; a failed code exchange). Both calls run in a spawned
  task so a panic there becomes a 502 page rather than a dropped
  connection.
- atrium's in-memory state store never expires entries; auth substitutes
  one that forgets a login after ten minutes.
