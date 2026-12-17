// lan/discovery.mjs — the discovery bot. finds every netplay server
// record on the network it watches and publishes what it found two ways.
//
// the records (lexicons/institute/baeddel/net/, ruled 2026-12-03), both
// in the operator's repo under the same record key (the server's name):
//
//   <nsid>.server    the open base, for any port: host, port, game ("pd",
//                    "ge"), client ("fojo", "pd-port", "pdz", "midas"),
//                    proto (comparable only within one client), updated_at
//   <nsid>.captains  optional: standing captains, the current captain
//   <nsid>.build     optional, fojo-only for now: which build the server
//                    runs (bundle id, label, channel, mod set id); its
//                    sidecar writes it from pd's api.json (NSID ruled
//                    2026-12-17)
//
// a captains or build record with no server record beside it is kept but
// not shown.
//
// the two outputs:
//
//   - $DISCOVERY_OUT, in servers.json's shape (sockcore::servers::
//     ServersFile, plus did / uri / seen_at per entry), which
//     `fojo-helper servers --url` already reads
//   - an app.bsky.graph.list in the bot's own repo, one item per operator
//     did with at least one server, when the bot has an account
//
// how it finds them:
//
//   backfill  on start and every DISCOVERY_RESCAN seconds: which repos
//             hold the collection (listReposByCollection on DISCOVERY_SYNC;
//             a single PDS does not have that, so every repo it hosts via
//             listRepos), then listRecords on each repo's own PDS. a
//             backfill replaces what the bot knew, so a record deleted
//             while the bot was down is gone after it.
//   live      subscribeRepos on DISCOVERY_SYNC, filtered to the
//             collection, resuming from the saved cursor. a relay and a
//             single PDS speak the same protocol; on the Mac this is the
//             PDS's own firehose. jetstream (salmacis) is a different
//             input, the rest of this file stays.
//
// commits are checked against the repo's signing key from the PLC.
// spoofing (an operator listing a host that isn't theirs) is an accepted
// risk (2026-10-28); pd's direct query is what says a server is real.
//
// env (all optional):
//   DISCOVERY_SYNC      base of the relay or PDS, default https://pds.fojo.lan
//                       (compose.yaml: DISCOVERY_INPUT names a relay; unset, the PDS)
//   DISCOVERY_JETSTREAM base of a jetstream (jetstream.mjs). set, live changes
//                       come from it instead of DISCOVERY_SYNC's firehose;
//                       backfill still asks DISCOVERY_SYNC. an event there is
//                       a hint: the records are read from the repo's own PDS
//   DISCOVERY_PLC       default https://plc.fojo.lan
//   DISCOVERY_OUT       default ./data/public/fojo/discovered.json
//   DISCOVERY_STATE     default ./data/discovery.json (the firehose cursor)
//   DISCOVERY_RESCAN    seconds between backfills, default 3600; 0 = start only
//   DISCOVERY_ACCOUNT   the bot's handle or did, for the list; unset = file only
//   DISCOVERY_PASSWORD  its (app) password
//   DISCOVERY_ACCOUNT_PDS  where to sign in, default DISCOVERY_SYNC
//   DISCOVERY_LIST_NAME default "fojo servers"
//   DISCOVERY_PRIVATE_NET  1 = allow private addresses (the LAN stack only)
//   FOJO_NSID           default institute.baeddel.net (ruled 2026-12-03); the
//                       collections are $FOJO_NSID.server, .captains, .build
import fs from 'node:fs'
import path from 'node:path'
import { Firehose } from '@atproto/sync'
import { IdResolver } from '@atproto/identity'
import { safeFetchWrap } from '@atproto-labs/fetch-node'
import { Jetstream } from './jetstream.mjs'

const env = (k, d) => process.env[k] || d
const SYNC = env('DISCOVERY_SYNC', 'https://pds.fojo.lan').replace(/\/+$/, '')
const PLC = env('DISCOVERY_PLC', 'https://plc.fojo.lan')
const JETSTREAM = env('DISCOVERY_JETSTREAM', '').replace(/\/+$/, '')
const INPUT = JETSTREAM || SYNC // where live changes come from: what a cursor counts
const OUT = path.resolve(env('DISCOVERY_OUT', './data/public/fojo/discovered.json'))
const STATE = path.resolve(env('DISCOVERY_STATE', './data/discovery.json'))
const RESCAN = Number(env('DISCOVERY_RESCAN', 3600))
const ACCOUNT = env('DISCOVERY_ACCOUNT', '')
const PASSWORD = env('DISCOVERY_PASSWORD', '')
const ACCOUNT_PDS = env('DISCOVERY_ACCOUNT_PDS', SYNC).replace(/\/+$/, '')
const LIST_NAME = env('DISCOVERY_LIST_NAME', 'fojo servers')
const NS = env('FOJO_NSID', 'institute.baeddel.net')
const NSID = NS + '.server'
const CAPTAINS = NS + '.captains'
const BUILD = NS + '.build'
const COLLECTIONS = [NSID, CAPTAINS, BUILD]
const PRIVATE_NET = env('DISCOVERY_PRIVATE_NET', '') === '1'
const DEFAULT_PORT = 27100

// every url past DISCOVERY_SYNC and the bot's own PDS comes out of a DID
// document anyone can write, so by default the bot only fetches public
// https on :443 (the identity package's SSRF guard). a LAN is all private
// addresses: DISCOVERY_PRIVATE_NET=1 turns the guard off, for the LAN only.
const netFetch = PRIVATE_NET
  ? globalThis.fetch
  : safeFetchWrap({ allowIpHost: false, allowImplicitRedirect: false })

const log = (...a) => console.log(new Date().toISOString(), ...a)
// node's fetch says only "fetch failed"; the reason (a certificate that
// does not match, a refused connection) is on .cause
const why = (e) => {
  const c = e?.cause
  return c ? `${e.message}: ${c.code ? c.code + ' ' : ''}${c.message ?? c}` : e?.message ?? String(e)
}
const warn = (...a) => console.error(new Date().toISOString(), ...a)

// ---- xrpc over fetch ----------------------------------------------------
const ours = (base) => base === SYNC || base === ACCOUNT_PDS
const xrpc = async (base, method, { params, body, token } = {}) => {
  const u = new URL(`/xrpc/${method}`, base)
  for (const [k, v] of Object.entries(params ?? {})) {
    if (v !== undefined) u.searchParams.set(k, String(v))
  }
  const headers = {}
  if (body) headers['content-type'] = 'application/json'
  if (token) headers.authorization = `Bearer ${token}`
  const res = await (ours(base) ? fetch : netFetch)(u, {
    method: body ? 'POST' : 'GET',
    headers,
    body: body ? JSON.stringify(body) : undefined,
    redirect: 'error',
    signal: AbortSignal.timeout(15000),
  })
  const text = await res.text()
  let json
  try {
    json = text ? JSON.parse(text) : {}
  } catch {
    json = { error: 'NotJson', message: text.slice(0, 200) }
  }
  if (!res.ok) {
    const e = new Error(`${method}: ${res.status} ${json.error ?? ''} ${json.message ?? ''}`.trim())
    e.status = res.status
    e.error = json.error
    throw e
  }
  return json
}

// ---- what a record may say ----------------------------------------------
const str = (x, max) => (typeof x === 'string' && x.length > 0 && x.length <= max ? x : undefined)
const int = (x, lo, hi) => (Number.isInteger(x) && x >= lo && x <= hi ? x : undefined)
// game and client are short lowercase names: "pd", "ge", "fojo", "pd-port"
const slug = (x) => (typeof x === 'string' && /^[a-z0-9][a-z0-9-]{0,31}$/.test(x) ? x : undefined)
const when = (x) => {
  const t = str(x, 64)
  return t && !Number.isNaN(Date.parse(t)) ? t : undefined
}

// the base: what any port needs to list a server and say if it can join
const cleanServer = (rkey, v) => {
  if (!v || typeof v !== 'object') return null
  const host = str(v.host, 253)
  const game = slug(v.game)
  const client = slug(v.client)
  if (!host || /[\s/]/.test(host) || !game || !client) return null
  if (v.name !== undefined && v.name !== rkey) {
    warn(`record ${rkey}: name ${JSON.stringify(v.name)} is not its key, using the key`)
  }
  const out = {
    name: rkey,
    host,
    port: int(v.port, 1, 65535) ?? DEFAULT_PORT,
    game,
    client,
    proto: int(v.proto, 0, 2 ** 31) ?? 0,
  }
  const updated = when(v.updated_at)
  if (updated) out.updated_at = updated
  return out
}

// the captains: the same rules sockcore applies to servers.json, so
// uuid: never stands
const cleanCaptains = (v) => {
  if (!v || typeof v !== 'object') return null
  const out = {
    standing: Array.isArray(v.standing)
      ? v.standing.filter((p) => typeof p === 'string' && /^(account|pk):./.test(p)).slice(0, 64)
      : [],
  }
  const captain = str(v.captain, 256)
  const captainName = str(v.captain_name, 64)
  const updated = when(v.updated_at)
  if (captain) out.captain = captain
  if (captainName) out.captain_name = captainName
  if (updated) out.captains_updated_at = updated
  return out
}

// which build: the same rules sockcore's ServerEntry applies when it reads
// servers.json, so a value one side keeps the other keeps too
const HASH = /^[0-9a-f]{64}$/
const CHANNELS = ['stable', 'test', 'unpublished']
const BUILD_LABEL_MAX = 64
const cleanBuild = (v) => {
  if (!v || typeof v !== 'object') return null
  const out = {}
  if (typeof v.build === 'string' && HASH.test(v.build)) out.build = v.build
  if (typeof v.build_label === 'string') {
    const label = Array.from(v.build_label.replace(/[\u0000-\u001f\u007f-\u009f]/g, ''))
      .slice(0, BUILD_LABEL_MAX)
      .join('')
    if (label.trim()) out.build_label = label
  }
  if (CHANNELS.includes(v.channel)) out.channel = v.channel
  if (typeof v.modset === 'string' && HASH.test(v.modset)) out.modset = v.modset
  const updated = when(v.updated_at)
  if (updated) out.build_updated_at = updated
  return out
}

// ---- what the bot knows -------------------------------------------------
// key `${did}/${rkey}` -> { did, rkey, uri, server?, captains?, build?, seen_at }
let known = new Map()
const key = (did, rkey) => `${did}/${rkey}`
const listed = (m) => [...m.values()].filter((e) => e.server)

// each collection's slot in an entry, and what cleans its record
const SLOT = { [NSID]: 'server', [CAPTAINS]: 'captains', [BUILD]: 'build' }
const CLEAN = {
  server: (rkey, v) => cleanServer(rkey, v),
  captains: (_rkey, v) => cleanCaptains(v),
  build: (_rkey, v) => cleanBuild(v),
}
const anySlot = (e) => Boolean(e.server || e.captains || e.build)

// a record of any collection lands in its slot; an unusable one empties it
const put = (into, coll, did, rkey, value) => {
  const k = key(did, rkey)
  const e = into.get(k) ?? { did, rkey, uri: `at://${did}/${NSID}/${rkey}` }
  const field = SLOT[coll]
  const v = CLEAN[field](rkey, value)
  if (v) {
    e[field] = v
  } else {
    if (e[field]) warn(`${did} ${coll} ${rkey}: no longer a usable record, dropped`)
    else warn(`${did} ${coll} ${rkey}: not a usable record, ignored`)
    delete e[field]
  }
  e.seen_at = new Date().toISOString()
  if (anySlot(e)) into.set(k, e)
  else into.delete(k)
}
const unput = (into, coll, did, rkey) => {
  const k = key(did, rkey)
  const e = into.get(k)
  if (!e) return
  delete e[SLOT[coll]]
  if (!anySlot(e)) into.delete(k)
}
const dropDid = (into, did) => {
  for (const k of [...into.keys()]) if (k.startsWith(`${did}/`)) into.delete(k)
}

// ---- output: the file ----------------------------------------------------
let lastWritten = ''
const writeOut = () => {
  // the base, its captains and its build, joined: servers.json's shape,
  // plus did / uri / seen_at, and standing always present (sockcore reads it)
  const servers = listed(known)
    .sort((a, b) => (a.did === b.did ? a.rkey.localeCompare(b.rkey) : a.did.localeCompare(b.did)))
    .map((e) => ({
      ...e.server,
      standing: [],
      ...(e.captains ?? {}),
      ...(e.build ?? {}),
      did: e.did,
      uri: e.uri,
      seen_at: e.seen_at,
    }))
  // seen_at moves on every rescan; only rewrite for a change worth one
  const shape = JSON.stringify(servers.map(({ seen_at, ...s }) => s))
  if (shape === lastWritten) return
  lastWritten = shape
  const body = { version: 1, generated_at: new Date().toISOString(), collections: COLLECTIONS, servers }
  fs.mkdirSync(path.dirname(OUT), { recursive: true })
  const tmp = OUT + '.tmp'
  fs.writeFileSync(tmp, JSON.stringify(body, null, 2) + '\n')
  fs.renameSync(tmp, OUT)
  log(`wrote ${servers.length} server(s) to ${OUT}`)
  listSoon()
}
let outTimer = null
const writeSoon = () => {
  clearTimeout(outTimer)
  outTimer = setTimeout(writeOut, 300)
}

// ---- output: the list ------------------------------------------------------
let session = null
const login = async () => {
  session = await xrpc(ACCOUNT_PDS, 'com.atproto.server.createSession', {
    body: { identifier: ACCOUNT, password: PASSWORD },
  })
  log(`signed in as ${session.handle} (${session.did})`)
}
const authed = async (method, opts) => {
  if (!session) await login()
  try {
    return await xrpc(ACCOUNT_PDS, method, { ...opts, token: session.accessJwt })
  } catch (e) {
    if (e.error !== 'ExpiredToken' && e.status !== 401) throw e
    await login()
    return xrpc(ACCOUNT_PDS, method, { ...opts, token: session.accessJwt })
  }
}
const listAll = async (base, repo, collection, token) => {
  const out = []
  let cursor
  do {
    const r = await xrpc(base, 'com.atproto.repo.listRecords', {
      params: { repo, collection, limit: 100, cursor },
      token,
    })
    out.push(...(r.records ?? []))
    cursor = r.records?.length ? r.cursor : undefined
  } while (cursor)
  return out
}
const rkeyOf = (uri) => uri.split('/').pop()

let listUri = null
const ensureList = async () => {
  if (listUri) return listUri
  if (!session) await login()
  const lists = await listAll(ACCOUNT_PDS, session.did, 'app.bsky.graph.list')
  const mine = lists.find((r) => r.value?.name === LIST_NAME)
  if (mine) {
    listUri = mine.uri
  } else {
    const r = await authed('com.atproto.repo.createRecord', {
      body: {
        repo: session.did,
        collection: 'app.bsky.graph.list',
        record: {
          $type: 'app.bsky.graph.list',
          purpose: 'app.bsky.graph.defs#curatelist',
          name: LIST_NAME,
          description: `netplay servers found by the discovery bot: every account with a ${NSID} record.`,
          createdAt: new Date().toISOString(),
        },
      },
    })
    listUri = r.uri
    log(`made the list ${listUri}`)
  }
  return listUri
}
const reconcileList = async () => {
  const uri = await ensureList()
  const want = new Set(listed(known).map((e) => e.did))
  const items = (await listAll(ACCOUNT_PDS, session.did, 'app.bsky.graph.listitem')).filter(
    (r) => r.value?.list === uri,
  )
  const have = new Map()
  for (const it of items) {
    const subject = it.value?.subject
    if (want.has(subject) && !have.has(subject)) {
      have.set(subject, it)
      continue
    }
    await authed('com.atproto.repo.deleteRecord', {
      body: { repo: session.did, collection: 'app.bsky.graph.listitem', rkey: rkeyOf(it.uri) },
    })
    log(`list: dropped ${subject}`)
  }
  for (const did of want) {
    if (have.has(did)) continue
    await authed('com.atproto.repo.createRecord', {
      body: {
        repo: session.did,
        collection: 'app.bsky.graph.listitem',
        record: { $type: 'app.bsky.graph.listitem', subject: did, list: uri, createdAt: new Date().toISOString() },
      },
    })
    log(`list: added ${did}`)
  }
}
// one reconcile at a time; a change while one runs queues exactly one more
let listRunning = null
let listAgain = false
const listSoon = () => {
  if (!ACCOUNT || !PASSWORD) return
  if (listRunning) {
    listAgain = true
    return
  }
  listRunning = reconcileList()
    .catch((e) => {
      warn(`list: ${why(e)}`)
      listUri = null
    })
    .finally(() => {
      listRunning = null
      if (listAgain) {
        listAgain = false
        listSoon()
      }
    })
}

// ---- backfill --------------------------------------------------------------
const idResolver = new IdResolver({ plcUrl: PLC, ...(PRIVATE_NET ? { fetch: globalThis.fetch } : {}) })
// the repo's PDS, from its DID document. https only.
const pdsOf = async (did) => {
  const doc = await idResolver.did.resolve(did)
  const svc = (doc?.service ?? []).find(
    (s) => (s.id === '#atproto_pds' || s.id === `${did}#atproto_pds`) && s.type === 'AtprotoPersonalDataServer',
  )
  const url = typeof svc?.serviceEndpoint === 'string' ? svc.serviceEndpoint : undefined
  if (!url) return undefined
  const proto = new URL(url).protocol
  if (proto === 'https:') return url.replace(/\/+$/, '')
  throw new Error(`${did}: pds ${url} is not https`)
}

let saidSingle = false
const reposWithCollection = async () => {
  try {
    const dids = []
    let cursor
    do {
      const r = await xrpc(SYNC, 'com.atproto.sync.listReposByCollection', {
        params: { collection: NSID, limit: 1000, cursor },
      })
      dids.push(...(r.repos ?? []).map((x) => x.did))
      cursor = r.repos?.length ? r.cursor : undefined
    } while (cursor)
    return { how: 'listReposByCollection', dids }
  } catch (e) {
    // a network error is a real failure; any http answer means this host
    // does not do it (a plain PDS answers 401: it would proxy the call to
    // an appview it does not have)
    if (e.status === undefined) throw e
    if (!saidSingle) warn(`${SYNC} has no listReposByCollection (${e.status}); listing every repo it hosts`)
    saidSingle = true
  }
  // a single PDS: every repo it hosts. fine for one PDS, not for a network.
  const dids = []
  let cursor
  do {
    const r = await xrpc(SYNC, 'com.atproto.sync.listRepos', { params: { limit: 1000, cursor } })
    for (const repo of r.repos ?? []) if (repo.active !== false) dids.push(repo.did)
    cursor = r.repos?.length ? r.cursor : undefined
  } while (cursor)
  return { how: 'listRepos', dids }
}

const fetchDid = async (into, did) => {
  const pds = await pdsOf(did)
  if (!pds) throw new Error(`${did} names no pds`)
  const [servers, captains, builds] = [
    await listAll(pds, did, NSID),
    await listAll(pds, did, CAPTAINS),
    await listAll(pds, did, BUILD),
  ]
  dropDid(into, did)
  for (const r of servers) put(into, NSID, did, rkeyOf(r.uri), r.value)
  for (const r of captains) put(into, CAPTAINS, did, rkeyOf(r.uri), r.value)
  for (const r of builds) put(into, BUILD, did, rkeyOf(r.uri), r.value)
}

// live changes that land while a backfill runs are applied to what it
// builds as well, so the swap at its end cannot lose one.
let during = null
const apply = (fn) => {
  fn(known)
  during?.push(fn)
}

// a repo we could not reach is asked again soon, not at the next rescan. a
// bot that starts while a PDS is still coming up (a relay answers for it
// all the same) would otherwise publish a list without its servers for an
// hour. 15s, doubling to five minutes, back to 15s once everyone answers.
let retryTimer = null
let retryWait = 15
const armRetry = (what) => {
  if (retryTimer) return
  const wait = retryWait
  retryWait = Math.min(retryWait * 2, 300)
  log(`${what}; asking again in ${wait}s`)
  retryTimer = setTimeout(() => {
    retryTimer = null
    backfill().catch((e) => {
      warn(`retry: ${why(e)}`)
      armRetry('the retry failed')
    })
  }, wait * 1000)
}

const backfill = async () => {
  during = []
  const { how, dids } = await reposWithCollection().catch((e) => {
    during = null
    throw e
  })
  const next = new Map()
  let failed = 0
  for (const did of dids) {
    try {
      await fetchDid(next, did)
    } catch (e) {
      failed++
      warn(`backfill ${did}: ${why(e)}`)
      // keep what we knew about a repo we could not reach this time
      for (const [k, v] of known) if (v.did === did) next.set(k, v)
    }
  }
  for (const fn of during) fn(next)
  during = null
  known = next
  log(`backfill (${how}): ${dids.length} repo(s), ${listed(known).length} server(s)${failed ? `, ${failed} unreachable` : ''}`)
  writeSoon()
  if (failed) armRetry(`${failed} repo(s) unreachable`)
  else retryWait = 15
}

// ---- the cursor ------------------------------------------------------------
let cursor
try {
  const saved = JSON.parse(fs.readFileSync(STATE, 'utf8'))
  // a cursor counts one host's events. one saved against another input (the
  // PDS, before a relay took its place) means nothing to this one.
  if (saved.sync === undefined || saved.sync === INPUT) cursor = saved.cursor
  else log(`the saved cursor ${saved.cursor} was ${saved.sync}'s, not ${INPUT}'s; starting from now`)
} catch {}
let cursorTimer = null
const saveCursor = () => {
  if (cursor === undefined) return
  fs.mkdirSync(path.dirname(STATE), { recursive: true })
  fs.writeFileSync(STATE + '.tmp', JSON.stringify({ cursor, sync: INPUT }) + '\n')
  fs.renameSync(STATE + '.tmp', STATE)
}
const saveCursorSoon = () => {
  if (cursorTimer) return
  cursorTimer = setTimeout(() => {
    cursorTimer = null
    saveCursor()
  }, 2000)
}

// ---- live --------------------------------------------------------------------
const refetch = (did) =>
  fetchDid(known, did)
    .then(writeSoon)
    .catch((e) => warn(`refetch ${did}: ${why(e)}`))

const handleEvent = async (evt) => {
  switch (evt.event) {
    case 'create':
    case 'update':
      if (!COLLECTIONS.includes(evt.collection)) break
      apply((m) => put(m, evt.collection, evt.did, evt.rkey, evt.record))
      log(`${evt.event} ${evt.did} ${evt.collection} ${evt.rkey}`)
      writeSoon()
      break
    case 'delete':
      if (!COLLECTIONS.includes(evt.collection)) break
      apply((m) => unput(m, evt.collection, evt.did, evt.rkey))
      log(`delete ${evt.did} ${evt.collection} ${evt.rkey}`)
      writeSoon()
      break
    case 'account':
      if (evt.active) await refetch(evt.did)
      else {
        apply((m) => dropDid(m, evt.did))
        log(`account ${evt.did} is ${evt.status ?? 'inactive'}, its servers dropped`)
        writeSoon()
      }
      break
    case 'sync':
      // the repo was reset or resynced: what it holds now is what counts
      await refetch(evt.did)
      break
  }
  cursor = evt.seq
  saveCursorSoon()
}

// ---- live, from a jetstream ---------------------------------------------------
// a jetstream event is not signed, so it is taken as a hint that a repo
// changed and the repo's own PDS is asked what it holds now: the same read a
// backfill does, a moment after the hint so a server record and its captains
// record written together cost one read. account and sync events come for
// every account on the network (the collection filter is for commits only),
// so those count only for accounts we already list.
const hinted = new Map()
const refetchSoon = (did) => {
  if (hinted.has(did)) return
  hinted.set(
    did,
    setTimeout(() => {
      hinted.delete(did)
      refetch(did)
    }, 300),
  )
}
const listsDid = (did) => {
  for (const v of known.values()) if (v.did === did) return true
  return false
}
const handleHint = async (evt) => {
  if (evt.kind === 'commit') {
    if (COLLECTIONS.includes(evt.collection)) {
      log(`hint: ${evt.operation} ${evt.did} ${evt.collection} ${evt.rkey}`)
      refetchSoon(evt.did)
    }
  } else if (evt.kind === 'account' && listsDid(evt.did)) {
    if (evt.active === false) {
      apply((m) => dropDid(m, evt.did))
      log(`account ${evt.did} is ${evt.status ?? 'inactive'}, its servers dropped`)
      writeSoon()
    } else refetchSoon(evt.did)
  } else if (evt.kind === 'sync' && listsDid(evt.did)) {
    refetchSoon(evt.did)
  }
  if (evt.seq !== undefined && evt.seq !== null) {
    cursor = evt.seq
    saveCursorSoon()
  }
}

const live = JETSTREAM
  ? new Jetstream({
      base: JETSTREAM,
      collections: COLLECTIONS,
      getCursor: () => cursor,
      onEvent: handleHint,
      onOpen: (url) => log(`jetstream: ${url}`),
      onError: (err) => warn(`jetstream: ${why(err)}`),
    })
  : new Firehose({
      idResolver,
      service: SYNC.replace(/^http/, 'ws'),
      filterCollections: COLLECTIONS,
      excludeIdentity: true,
      getCursor: () => cursor,
      handleEvent,
      onError: (err) => warn(`firehose: ${why(err)}`),
    })

// ---- go ----------------------------------------------------------------------
log(`watching ${SYNC}${JETSTREAM ? ` (live: jetstream ${JETSTREAM})` : ''} for ${COLLECTIONS.join(' + ')}; plc ${PLC}; out ${OUT}${ACCOUNT ? `; list as ${ACCOUNT}` : '; no list'}`)
// backfill first, then the firehose from the saved cursor: a replay
// re-applies events in order and lands on the state they ended in.
for (;;) {
  try {
    await backfill()
    break
  } catch (e) {
    warn(`backfill: ${why(e)}; again in 5s`)
    await new Promise((r) => setTimeout(r, 5000))
  }
}
Promise.resolve(live.start()).catch((e) => warn(`live: ${why(e)}`))
if (!JETSTREAM) log(`firehose: ${SYNC.replace(/^http/, 'ws')}${cursor !== undefined ? ` from ${cursor}` : ''}`)
if (RESCAN > 0) {
  setInterval(() => backfill().catch((e) => warn(`rescan: ${why(e)}`)), RESCAN * 1000).unref?.()
}

const stop = async () => {
  log('stopping')
  await live.destroy().catch(() => {})
  saveCursor()
  process.exit(0)
}
process.on('SIGINT', stop)
process.on('SIGTERM', stop)
