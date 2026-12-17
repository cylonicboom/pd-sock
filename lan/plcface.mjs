// lan/plcface.mjs - the LAN's PLC, answering the way plc.directory does.
//
// @did-plc/server 0.0.1 (the only one on npm) writes a DID document's key the
// old way: type EcdsaSecp256k1VerificationKey2019, publicKeyMultibase the bare
// uncompressed point. plc.directory has long since moved to type Multikey with
// the did:key form (multicodec prefix, compressed). readers written against
// the real network only know the new one: jetstream's verifier refused every
// live commit here with "unknown multicodec prefix [0x04, ..]" (2026-12-06).
//
// so the PLC listens on an inner port and this stands on its public one: every
// request goes through untouched except GET /<did>, whose document is rewritten
// from the PLC's own /<did>/data (which has the keys as did:key already).
import http from 'node:http'

const DID_PATH = /^\/(did:plc:[a-z2-7]+)\/?$/

// doc: what the old server returns for /<did>. data: its /<did>/data.
export const modernDidDoc = (doc, data) => {
  const did = doc?.id
  const keys = data?.verificationMethods
  if (typeof did !== 'string' || !keys || !Array.isArray(doc.verificationMethod)) return doc
  const out = { ...doc }
  out['@context'] = ['https://www.w3.org/ns/did/v1', 'https://w3id.org/security/multikey/v1']
  out.verificationMethod = doc.verificationMethod.map((vm) => {
    const name = String(vm?.id ?? '').split('#').pop()
    const key = keys[name]
    if (typeof key !== 'string' || !key.startsWith('did:key:')) return vm
    return { id: `${did}#${name}`, type: 'Multikey', controller: did, publicKeyMultibase: key.slice('did:key:'.length) }
  })
  return out
}

const getJson = (port, path) =>
  new Promise((resolve, reject) => {
    http
      .get({ host: '127.0.0.1', port, path }, (res) => {
        const chunks = []
        res.on('data', (c) => chunks.push(c))
        res.on('end', () => {
          const body = Buffer.concat(chunks)
          let json = null
          try {
            json = JSON.parse(body.toString('utf8'))
          } catch {}
          resolve({ status: res.statusCode, headers: res.headers, body, json })
        })
      })
      .on('error', reject)
  })

// listens on `port`, forwards to the PLC on `inner`. resolves to the server.
export const plcFace = ({ port, inner }) =>
  new Promise((resolve, reject) => {
    const server = http.createServer(async (req, res) => {
      const m = req.method === 'GET' ? DID_PATH.exec(new URL(req.url, 'http://x').pathname) : null
      if (m) {
        try {
          const doc = await getJson(inner, `/${m[1]}`)
          if (doc.status === 200 && doc.json) {
            const data = await getJson(inner, `/${m[1]}/data`)
            const body = JSON.stringify(data.status === 200 ? modernDidDoc(doc.json, data.json) : doc.json)
            res.writeHead(200, { 'content-type': 'application/did+ld+json; charset=utf-8', 'access-control-allow-origin': '*' })
            return res.end(body)
          }
          res.writeHead(doc.status ?? 502, { 'content-type': doc.headers['content-type'] ?? 'application/json' })
          return res.end(doc.body)
        } catch (e) {
          res.writeHead(502, { 'content-type': 'text/plain' })
          return res.end(`plc: ${e?.message ?? e}`)
        }
      }
      const up = http.request({ host: '127.0.0.1', port: inner, path: req.url, method: req.method, headers: req.headers }, (r) => {
        res.writeHead(r.statusCode ?? 502, r.headers)
        r.pipe(res)
      })
      up.on('error', (e) => {
        res.writeHead(502, { 'content-type': 'text/plain' })
        res.end(`plc: ${e?.message ?? e}`)
      })
      req.pipe(up)
    })
    server.on('error', reject)
    server.listen(port, () => resolve(server))
  })
