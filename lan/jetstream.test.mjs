// node --test lan/jetstream.test.mjs
// the client against a stand-in jetstream: a websocket server small enough
// to write here (text frames out, nothing read but the handshake).
import test from 'node:test'
import assert from 'node:assert/strict'
import http from 'node:http'
import crypto from 'node:crypto'
import { Jetstream, jetstreamUrl, normalize, isV1 } from './jetstream.mjs'

const frame = (text) => {
  const b = Buffer.from(text)
  const head = b.length < 126 ? Buffer.from([0x81, b.length]) : Buffer.from([0x81, 126, b.length >> 8, b.length & 255])
  return Buffer.concat([head, b])
}

// answers every upgrade; calls onConnect(url, send, close) for each one
const standIn = (onConnect) =>
  new Promise((resolve) => {
    const server = http.createServer()
    const socks = new Set()
    server.on('upgrade', (req, sock) => {
      socks.add(sock)
      sock.on('close', () => socks.delete(sock))
      sock.on('error', () => {})
      const accept = crypto.createHash('sha1').update(req.headers['sec-websocket-key'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11').digest('base64')
      const proto = req.headers['sec-websocket-protocol']
      sock.write(
        'HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n' +
          `Sec-WebSocket-Accept: ${accept}\r\n` + (proto ? `Sec-WebSocket-Protocol: ${proto.split(',')[0].trim()}\r\n` : '') + '\r\n',
      )
      onConnect(new URL(req.url, 'http://x'), (obj) => sock.write(frame(JSON.stringify(obj))), () => sock.destroy(), req)
    })
    server.listen(0, '127.0.0.1', () =>
      resolve({
        base: `http://127.0.0.1:${server.address().port}`,
        close: () => {
          for (const s of socks) s.destroy()
          return new Promise((r) => server.close(r))
        },
      }),
    )
  })

const until = async (cond, ms = 4000) => {
  const end = Date.now() + ms
  while (!cond()) {
    if (Date.now() > end) throw new Error('timed out waiting')
    await new Promise((r) => setTimeout(r, 20))
  }
}

test('the address: v2 by default, v1 when the base says /subscribe', () => {
  assert.equal(isV1('https://js.example'), false)
  assert.equal(isV1('wss://js.example/subscribe'), true)
  assert.equal(
    jetstreamUrl('https://js.example', ['a.b.c', 'a.b.d'], 7),
    'wss://js.example/xrpc/network.bsky.jetstream.subscribeEvents?collections=a.b.c&collections=a.b.d&cursor=7',
  )
  assert.equal(jetstreamUrl('http://10.0.0.1:6008/subscribe', ['a.b.c']), 'ws://10.0.0.1:6008/subscribe?wantedCollections=a.b.c')
})

test('both shapes read as one', () => {
  const v2 = normalize({
    $type: 'message',
    payload: { $type: 'network.bsky.jetstream.subscribeEvents#commit', did: 'did:plc:x', seq: 12, operation: 'create', collection: 'a.b.c', rkey: 'k', record: { host: 'h' } },
  })
  assert.deepEqual(v2, { kind: 'commit', did: 'did:plc:x', seq: 12, operation: 'create', collection: 'a.b.c', rkey: 'k', record: { host: 'h' } })
  const v1 = normalize({ did: 'did:plc:x', time_us: 99, kind: 'commit', commit: { operation: 'delete', collection: 'a.b.c', rkey: 'k' } })
  assert.deepEqual(v1, { kind: 'commit', did: 'did:plc:x', seq: 99, operation: 'delete', collection: 'a.b.c', rkey: 'k', record: undefined })
  assert.deepEqual(normalize({ did: 'did:plc:x', time_us: 5, kind: 'account', account: { active: false, status: 'takendown' } }), {
    kind: 'account', did: 'did:plc:x', seq: 5, active: false, status: 'takendown',
  })
  assert.equal(normalize({ hello: 1 }), null)
  assert.equal(normalize('nope'), null)
})

test('events arrive, and a drop comes back from the cursor', async () => {
  const urls = []
  let n = 0
  const srv = await standIn((url, send, close, req) => {
    urls.push(url)
    n++
    assert.equal(req.headers['sec-websocket-protocol'], 'xrpc.v1.json')
    if (n === 1) {
      send({ $type: 'message', payload: { $type: 'network.bsky.jetstream.subscribeEvents#commit', did: 'did:plc:a', seq: 1, operation: 'create', collection: 'i.b.n.server', rkey: 'one', record: {} } })
      send({ $type: 'message', payload: { $type: 'network.bsky.jetstream.subscribeEvents#commit', did: 'did:plc:a', seq: 2, operation: 'delete', collection: 'i.b.n.server', rkey: 'one' } })
      setTimeout(close, 60) // the server goes away
    } else {
      send({ $type: 'message', payload: { $type: 'network.bsky.jetstream.subscribeEvents#commit', did: 'did:plc:b', seq: 3, operation: 'create', collection: 'i.b.n.server', rkey: 'two', record: {} } })
    }
  })
  const seen = []
  let cursor
  const js = new Jetstream({
    base: srv.base,
    collections: ['i.b.n.server', 'i.b.n.captains'],
    getCursor: () => cursor,
    onEvent: (e) => {
      seen.push(`${e.seq} ${e.operation} ${e.did} ${e.rkey}`)
      cursor = e.seq
    },
  })
  await js.start()
  await until(() => seen.length === 3)
  await js.destroy()
  await srv.close()
  assert.deepEqual(seen, ['1 create did:plc:a one', '2 delete did:plc:a one', '3 create did:plc:b two'])
  assert.equal(urls[0].searchParams.get('cursor'), null)
  assert.deepEqual(urls[0].searchParams.getAll('collections'), ['i.b.n.server', 'i.b.n.captains'])
  assert.equal(urls[1].searchParams.get('cursor'), '2')
})

test('a v1 base asks the v1 way and offers no subprotocol', async () => {
  let got
  const srv = await standIn((url, send, close, req) => {
    got = { path: url.pathname, wanted: url.searchParams.getAll('wantedCollections'), proto: req.headers['sec-websocket-protocol'] }
    send({ did: 'did:plc:a', time_us: 1700000000000000, kind: 'commit', commit: { operation: 'update', collection: 'i.b.n.server', rkey: 'one', record: {} } })
  })
  const seen = []
  const js = new Jetstream({ base: srv.base + '/subscribe', collections: ['i.b.n.server'], onEvent: (e) => seen.push(e) })
  await js.start()
  await until(() => seen.length === 1)
  await js.destroy()
  await srv.close()
  assert.deepEqual(got, { path: '/subscribe', wanted: ['i.b.n.server'], proto: undefined })
  assert.equal(seen[0].seq, 1700000000000000)
  assert.equal(seen[0].operation, 'update')
})
