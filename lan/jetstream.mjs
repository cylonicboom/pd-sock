// lan/jetstream.mjs - a jetstream client for the discovery bot. no
// dependencies, so its test runs with nothing installed.
//
// jetstream turns the firehose into JSON over a websocket, filtered by
// collection on the server. it is the cheap way to listen to a whole network
// for two collections. what it does not carry is proof: an event is not
// signed, so the bot takes one as a hint that a repo changed and reads the
// records from that repo's own PDS (discovery.mjs).
//
// two shapes are out there and both are read:
//
//   v2  wss://host/xrpc/network.bsky.jetstream.subscribeEvents
//         ?collections=A&collections=B&cursor=<seq>
//       { "$type": "message", "payload": { "$type": "...#commit", did, seq,
//         operation, collection, rkey, rev, cid, record } }
//   v1  wss://host/subscribe?wantedCollections=A&wantedCollections=B&cursor=<time_us>
//       { did, time_us, kind: "commit", commit: { operation, collection,
//         rkey, rev, cid, record } }
//
// a base address whose path ends in /subscribe is v1; anything else is v2.

export const isV1 = (base) => new URL(base).pathname.replace(/\/+$/, '').endsWith('/subscribe')

export const jetstreamUrl = (base, collections, cursor) => {
  const u = new URL(base)
  if (u.protocol === 'http:') u.protocol = 'ws:'
  if (u.protocol === 'https:') u.protocol = 'wss:'
  const v1 = isV1(base)
  if (!v1) u.pathname = u.pathname.replace(/\/+$/, '') + '/xrpc/network.bsky.jetstream.subscribeEvents'
  for (const c of collections) u.searchParams.append(v1 ? 'wantedCollections' : 'collections', c)
  if (cursor !== undefined && cursor !== null) u.searchParams.set('cursor', String(cursor))
  return u.toString()
}

// one event, whichever shape it came in, or null for what is not one:
//   { kind, did, seq, operation?, collection?, rkey?, record?, active?, status? }
// seq is what goes back as the cursor: v2's seq, v1's time_us.
export const normalize = (msg) => {
  if (!msg || typeof msg !== 'object') return null
  if (msg.$type === 'message' && msg.payload && typeof msg.payload === 'object') {
    const p = msg.payload
    const kind = String(p.$type ?? '').split('#').pop()
    if (!kind || typeof p.did !== 'string') return null
    const out = { kind, did: p.did, seq: p.seq ?? msg.cursor }
    if (kind === 'commit') {
      Object.assign(out, { operation: p.operation, collection: p.collection, rkey: p.rkey, record: p.record })
    } else if (kind === 'account') {
      const a = p.account ?? p
      Object.assign(out, { active: a.active, status: a.status })
    }
    return out
  }
  if (typeof msg.kind === 'string' && typeof msg.did === 'string') {
    const out = { kind: msg.kind, did: msg.did, seq: msg.time_us }
    if (msg.kind === 'commit' && msg.commit) {
      const c = msg.commit
      Object.assign(out, { operation: c.operation, collection: c.collection, rkey: c.rkey, record: c.record })
    } else if (msg.kind === 'account' && msg.account) {
      Object.assign(out, { active: msg.account.active, status: msg.account.status })
    }
    return out
  }
  return null
}

// connects, hands every event to onEvent, and comes back after a drop from
// wherever getCursor says (1s, doubling to a minute). delivery is at least
// once: the cursor is inclusive, so the last event is seen again.
export class Jetstream {
  constructor({ base, collections, getCursor, onEvent, onError, onOpen, WebSocketImpl }) {
    Object.assign(this, { base, collections, getCursor, onEvent, onError, onOpen, WebSocketImpl })
    this.ws = null
    this.wait = 1000
    this.timer = null
    this.stopped = true
  }

  async start() {
    this.stopped = false
    this.WebSocketImpl ??= globalThis.WebSocket ?? (await import('ws')).default
    this.connect()
  }

  connect() {
    if (this.stopped) return
    const url = jetstreamUrl(this.base, this.collections, this.getCursor?.())
    let ws
    try {
      ws = isV1(this.base) ? new this.WebSocketImpl(url) : new this.WebSocketImpl(url, ['xrpc.v1.json'])
    } catch (e) {
      this.onError?.(e)
      return this.retry()
    }
    this.ws = ws
    ws.addEventListener('open', () => {
      this.wait = 1000
      this.onOpen?.(url)
    })
    ws.addEventListener('message', (ev) => {
      let evt = null
      try {
        evt = normalize(JSON.parse(typeof ev.data === 'string' ? ev.data : Buffer.from(ev.data).toString('utf8')))
      } catch {}
      if (!evt) return
      Promise.resolve(this.onEvent(evt)).catch((e) => this.onError?.(e))
    })
    ws.addEventListener('error', (ev) => this.onError?.(ev.error ?? new Error(ev.message ?? 'websocket error')))
    ws.addEventListener('close', () => {
      if (this.ws === ws) this.ws = null
      this.retry()
    })
  }

  retry() {
    if (this.stopped || this.timer) return
    const wait = this.wait
    this.wait = Math.min(this.wait * 2, 60000)
    this.timer = setTimeout(() => {
      this.timer = null
      this.connect()
    }, wait)
  }

  async destroy() {
    this.stopped = true
    clearTimeout(this.timer)
    this.timer = null
    try {
      this.ws?.close()
    } catch {}
    this.ws = null
  }
}
