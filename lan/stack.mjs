// lan/stack.mjs — a LAN-only atproto stack: one PLC and one PDS, in one
// node process, for prototyping fojo-sock against. nothing here reaches
// plc.directory or bsky.social.
//
// the PDS is the real @atproto/pds in dev mode, on sqlite under $LAN_DATA.
// the PLC is @did-plc/server's in-memory database, snapshotted to
// $LAN_DATA/plc.json after every write and reloaded on boot, so DIDs
// survive a restart (the stock dev-env loses them).
//
// env (all optional):
//   LAN_HOST    the PDS's public hostname. default pds.fojo.lan. anything
//               but "localhost" makes the PDS advertise https://$LAN_HOST
//               (no port) — a TLS proxy on :443 is required; see Caddyfile.
//   LAN_HTTPS_PORT  the port the TLS front answers on, default 443. any
//               other value is appended to LAN_HOST, so every url the PDS
//               hands out carries it.
//   LAN_HANDLES comma list of handle suffixes, default ".fojo.lan"
//   LAN_DATA    data directory, default ./data
//   PLC_PORT    default 2582      PDS_PORT  default 2583
//   LAN_SERVERS path to servers.seed.json, default ./servers.seed.json; the
//               directory written from it lands in $LAN_DATA/public/fojo/
//   LAN_SEED    path to seed.json, default ./seed.json; accounts created
//               if missing; the result is written to $LAN_DATA/accounts.json
//   LAN_OPERATOR  the seeded account whose repo holds the server records,
//               default ops.fojo.lan
//   FOJO_NSID   the records' namespace, default institute.baeddel.net
import fs from 'node:fs'
import path from 'node:path'
import * as plc from '@did-plc/server'
import { plcFace } from './plcface.mjs'
import { CID } from 'multiformats/cid'
import { TestPds } from '@atproto/dev-env'

const env = (k, d) => process.env[k] ?? d
const httpsPort = env('LAN_HTTPS_PORT', '443')
// the PDS builds its public url as https://<hostname>, so a port other
// than 443 has to ride in the hostname itself.
const host = env('LAN_HOST', 'pds.fojo.lan') + (httpsPort === '443' ? '' : `:${httpsPort}`)
const handles = env('LAN_HANDLES', '.fojo.lan').split(',').map((s) => s.trim())
// seed.json and servers.seed.json are written for fojo.lan. under another
// LAN_DOMAIN (a real one, for a publicly trusted certificate) their names
// move with it: joanna.fojo.lan becomes joanna.<domain>.
const domain = env('LAN_DOMAIN', 'fojo.lan')
const here = (name) =>
  domain === 'fojo.lan' || typeof name !== 'string' ? name : name.replace(/\.fojo\.lan$/, `.${domain}`)
const data = path.resolve(env('LAN_DATA', './data'))
const plcPort = Number(env('PLC_PORT', 2582))
const pdsPort = Number(env('PDS_PORT', 2583))
const seedPath = path.resolve(env('LAN_SEED', './seed.json'))
fs.mkdirSync(path.join(data, 'pds'), { recursive: true })
fs.mkdirSync(path.join(data, 'blobs'), { recursive: true })

// ---- PLC: the mock db, made durable ---------------------------------
const plcFile = path.join(data, 'plc.json')
const db = plc.Database.mock()
if (fs.existsSync(plcFile)) {
  const raw = JSON.parse(fs.readFileSync(plcFile, 'utf8'))
  for (const [did, ops] of Object.entries(raw)) {
    db.contents[did] = ops.map((o) => ({
      ...o,
      cid: CID.parse(o.cid),
      createdAt: new Date(o.createdAt),
    }))
  }
  console.log(`plc: ${Object.keys(raw).length} dids from ${plcFile}`)
}
const snapshot = () => {
  const out = {}
  for (const [did, ops] of Object.entries(db.contents)) {
    out[did] = ops.map((o) => ({
      ...o,
      cid: o.cid.toString(),
      createdAt: o.createdAt.toISOString(),
    }))
  }
  const tmp = plcFile + '.tmp'
  fs.writeFileSync(tmp, JSON.stringify(out, null, 1))
  fs.renameSync(tmp, plcFile)
}
const addOp = db.validateAndAddOp.bind(db)
db.validateAndAddOp = async (did, op) => {
  await addOp(did, op)
  snapshot()
}
// the PLC itself sits on an inner port; plcface.mjs answers on the public one
// and hands out DID documents in plc.directory's present form (see there).
// the PDS keeps talking to the inner one, as it always has.
const plcInner = Number(env('PLC_INNER_PORT', plcPort + 10))
const plcServer = plc.PlcServer.create({ db, port: plcInner })
await plcServer.start()
const plcUrl = `http://localhost:${plcInner}`
const plcFront = await plcFace({ port: plcPort, inner: plcInner })
console.log(`plc: ${plcUrl}, faced on :${plcPort}`)

// ---- PDS -------------------------------------------------------------
const pds = await TestPds.create({
  port: pdsPort,
  hostname: host,
  didPlcUrl: plcUrl,
  dataDirectory: path.join(data, 'pds'),
  blobstoreDiskLocation: path.join(data, 'blobs'),
  serviceHandleDomains: handles,
  serviceName: 'fojo LAN PDS',
  enableDidDocWithSession: true,
})
const cfg = pds.ctx.cfg
console.log(
  `pds: listening :${pdsPort}, public ${cfg.service.publicUrl}, did ${cfg.service.did}, handles ${handles.join(' ')}`,
)

// ---- seed accounts ---------------------------------------------------
const accountsFile = path.join(data, 'accounts.json')
const accounts = fs.existsSync(accountsFile)
  ? JSON.parse(fs.readFileSync(accountsFile, 'utf8'))
  : {}
if (fs.existsSync(seedPath)) {
  const seed = JSON.parse(fs.readFileSync(seedPath, 'utf8'))
  for (const entry of seed) {
    const a = { ...entry, handle: here(entry.handle) }
    if (accounts[a.handle]) continue
    const res = await fetch(
      `http://localhost:${pdsPort}/xrpc/com.atproto.server.createAccount`,
      {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          handle: a.handle,
          email: a.email ?? `${a.handle}@fojo.invalid`,
          password: a.password,
        }),
      },
    )
    const body = await res.json()
    if (!res.ok) {
      console.error(`seed ${a.handle}: ${body.error}: ${body.message}`)
      continue
    }
    accounts[a.handle] = { did: body.did, password: a.password, note: a.note ?? '' }
    console.log(`seed: ${a.handle} -> ${body.did}`)
  }
  fs.writeFileSync(accountsFile, JSON.stringify(accounts, null, 2))
}
console.log(`accounts: ${accountsFile}`)

// ---- the directory ----------------------------------------------------
// servers.json, the file an operator publishes and every sidecar polls.
// written here from servers.seed.json so nobody types a DID: a standing
// entry that is a seeded handle becomes `account:<its did>`; `pk:` and
// `account:` entries pass through. caddy serves the result at
// https://auth.<domain>/fojo/servers.json (see Caddyfile).
// servers.seed.local.json (gitignored) wins when it is there: a box's own
// servers, with its own addresses, stay out of the repo.
const serversSeed = path.resolve(env('LAN_SERVERS',
  fs.existsSync('./servers.seed.local.json') ? './servers.seed.local.json' : './servers.seed.json'))
let dir = null
if (fs.existsSync(serversSeed)) {
  dir = JSON.parse(fs.readFileSync(serversSeed, 'utf8'))
  for (const srv of dir.servers ?? []) {
    srv.host = here(srv.host)
    srv.standing = (srv.standing ?? []).map(here).flatMap((p) => {
      if (p.startsWith('account:') || p.startsWith('pk:')) return [p]
      if (accounts[p]) return [`account:${accounts[p].did}`]
      console.error(`servers: ${srv.name}: standing entry ${p} is not a seeded handle, dropped`)
      return []
    })
  }
  const out = path.join(data, 'public', 'fojo')
  fs.mkdirSync(out, { recursive: true })
  const tmp = path.join(out, 'servers.json.tmp')
  fs.writeFileSync(tmp, JSON.stringify(dir, null, 2) + '\n')
  fs.renameSync(tmp, path.join(out, 'servers.json'))
  console.log(`servers: ${dir.servers?.length ?? 0} in ${path.join(out, 'servers.json')}`)
}
// ---- the registration records ----------------------------------------
// each server in the directory is also two records in the operator's repo,
// both keyed by the server's name (lexicons/institute/baeddel/net/):
// <nsid>.server, the open base any port writes (host, port, game, client,
// proto), and <nsid>.captains, its standing list. a seed entry with no
// game / client is fojo's own: pd / fojo. that is what a server writes
// for itself and what the
// discovery bot (discovery.mjs) finds on the firehose. on the LAN the
// operator is `ops` and the records are written here, so nobody types one;
// a record whose server left servers.seed.json is deleted. servers.json
// above stays: the sidecars still poll it for their standing lists.
//
// the NSID is institute.baeddel.net.server (ruled 2026-12-03); FOJO_NSID
// overrides the namespace for a test.
// LAN_OPERATOR names the account that holds the records, default ops.fojo.lan.
// ---- the relay ---------------------------------------------------------
// a PDS tells the relays it knows of that it is up (com.atproto.sync.
// requestCrawl). a relay that lost us while we were down marks us offline
// and does not come back on its own. LAN_RELAY is the relay's base address
// (compose.yaml: the bot's DISCOVERY_INPUT); unset, nobody is told. asked
// before the server records below are written, so the relay sees them.
const relay = env('LAN_RELAY', '').replace(/\/+$/, '')
const askRelay = async () => {
  try {
    const res = await fetch(`${relay}/xrpc/com.atproto.sync.requestCrawl`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ hostname: host }),
      signal: AbortSignal.timeout(10000),
    })
    if (res.ok) {
      console.log(`relay: ${relay} asked to crawl ${host}`)
      return true
    }
    console.error(`relay: ${relay} answered ${res.status} ${(await res.text()).slice(0, 160)}`)
  } catch (e) {
    console.error(`relay: ${relay}: ${e.message}`)
  }
  return false
}
if (relay) {
  if (await askRelay()) {
    await new Promise((r) => setTimeout(r, 2000)) // let it connect before we write
  } else {
    // not worth holding the boot for: keep asking in the background
    let left = 10
    const again = setInterval(async () => {
      if ((await askRelay()) || --left <= 0) clearInterval(again)
    }, 30000)
    again.unref?.()
  }
}

const NS = env('FOJO_NSID', 'institute.baeddel.net')
const NSID = NS + '.server'
const CAPTAINS = NS + '.captains'
// written by each lobby's sidecar, not here; only cleared here
const BUILD = NS + '.build'
const operator = here(env('LAN_OPERATOR', 'ops.fojo.lan'))
const local = `http://localhost:${pdsPort}`
const call = async (method, { params, body, token } = {}) => {
  const u = new URL(`/xrpc/${method}`, local)
  for (const [k, v] of Object.entries(params ?? {})) if (v !== undefined) u.searchParams.set(k, String(v))
  const headers = {}
  if (body) headers['content-type'] = 'application/json'
  if (token) headers.authorization = `Bearer ${token}`
  const res = await fetch(u, { method: body ? 'POST' : 'GET', headers, body: body ? JSON.stringify(body) : undefined })
  const json = await res.json().catch(() => ({}))
  if (!res.ok) throw new Error(`${method}: ${json.error ?? res.status}: ${json.message ?? ''}`)
  return json
}
if (dir && accounts[operator]) {
  try {
    const s = await call('com.atproto.server.createSession', {
      body: { identifier: operator, password: accounts[operator].password },
    })
    const now = new Date().toISOString()
    const names = new Set()
    const put = (collection, rkey, record) =>
      call('com.atproto.repo.putRecord', {
        token: s.accessJwt,
        body: { repo: s.did, collection, rkey, record: { $type: collection, ...record, updated_at: now } },
      })
    for (const srv of dir.servers ?? []) {
      names.add(srv.name)
      await put(NSID, srv.name, {
        name: srv.name,
        host: srv.host,
        port: srv.port,
        game: srv.game ?? 'pd',
        client: srv.client ?? 'fojo',
        proto: srv.proto,
      })
      await put(CAPTAINS, srv.name, {
        standing: srv.standing ?? [],
        ...(srv.captain ? { captain: srv.captain } : {}),
        ...(srv.captain_name ? { captain_name: srv.captain_name } : {}),
      })
    }
    // a server that left the seed takes its records with it, the build
    // record its sidecar wrote included
    for (const collection of [NSID, CAPTAINS, BUILD]) {
      let cursor
      do {
        const page = await call('com.atproto.repo.listRecords', { params: { repo: s.did, collection, limit: 100, cursor } })
        for (const r of page.records ?? []) {
          const rkey = r.uri.split('/').pop()
          if (names.has(rkey)) continue
          await call('com.atproto.repo.deleteRecord', { token: s.accessJwt, body: { repo: s.did, collection, rkey } })
          console.log(`records: ${collection} ${rkey} is not in ${path.basename(serversSeed)}, deleted`)
        }
        cursor = page.records?.length ? page.cursor : undefined
      } while (cursor)
    }
    console.log(`records: ${names.size} server(s) in ${operator}'s repo (${NSID} + ${CAPTAINS})`)
  } catch (e) {
    console.error(`records: ${e.message}`)
  }
} else if (dir) {
  console.error(`records: no seeded account ${operator}, no server records written`)
}
console.log('ready.')

const stop = async () => {
  console.log('stopping')
  await pds.close().catch(() => {})
  plcFront.close()
  await plcServer.destroy().catch(() => {})
  snapshot()
  process.exit(0)
}
process.on('SIGINT', stop)
process.on('SIGTERM', stop)
