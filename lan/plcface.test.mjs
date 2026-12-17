// node --test lan/plcface.test.mjs
import test from 'node:test'
import assert from 'node:assert/strict'
import http from 'node:http'
import { modernDidDoc, plcFace } from './plcface.mjs'

// what the LAN's PLC answered for ops on 2026-12-06
const DID = 'did:plc:qwa2zrv3y3j3f4vheugh63yh'
const OLD = {
  '@context': ['https://www.w3.org/ns/did/v1', 'https://w3id.org/security/suites/secp256k1-2019/v1'],
  id: DID,
  alsoKnownAs: ['at://ops.lan.baeddel.institute'],
  verificationMethod: [{ id: '#atproto', type: 'EcdsaSecp256k1VerificationKey2019', controller: DID,
    publicKeyMultibase: 'zSBA1d47LcWsNFxbSyJJmQSr2tCG1eEKC3Ng5Ds4XRZ6yx1tgTkfbmk8vj6ZJDra6XgkKv6zmtsH4Vuq9eB8hbZyd' }],
  service: [{ id: '#atproto_pds', type: 'AtprotoPersonalDataServer', serviceEndpoint: 'https://pds.lan.baeddel.institute' }],
}
const DATA = { did: DID, verificationMethods: { atproto: 'did:key:zQ3shdEqtzqSGSnNEkfaeHXcPdMBEZb2TX3KiPd1HXkjUmkYv' } }

test('the key becomes a Multikey in did:key form', () => {
  const doc = modernDidDoc(OLD, DATA)
  assert.deepEqual(doc.verificationMethod, [{ id: `${DID}#atproto`, type: 'Multikey', controller: DID,
    publicKeyMultibase: 'zQ3shdEqtzqSGSnNEkfaeHXcPdMBEZb2TX3KiPd1HXkjUmkYv' }])
  assert.deepEqual(doc.service, OLD.service)
  assert.deepEqual(doc.alsoKnownAs, OLD.alsoKnownAs)
  assert.equal(OLD.verificationMethod[0].type, 'EcdsaSecp256k1VerificationKey2019') // input untouched
})

test('a document it cannot read is passed as it came', () => {
  assert.equal(modernDidDoc(OLD, null), OLD)
  assert.deepEqual(modernDidDoc(OLD, { verificationMethods: {} }).verificationMethod, OLD.verificationMethod)
})

test('the face rewrites /<did> and passes the rest through', async () => {
  const seen = []
  const inner = http.createServer((req, res) => {
    seen.push(`${req.method} ${req.url}`)
    if (req.method === 'GET' && req.url === `/${DID}`) return res.end(JSON.stringify(OLD))
    if (req.url === `/${DID}/data`) return res.end(JSON.stringify(DATA))
    if (req.url === '/did:plc:aaaaaaaaaaaaaaaaaaaaaaaa') { res.writeHead(404, { 'content-type': 'application/json' }); return res.end('{"message":"DID not registered"}') }
    let body = ''
    req.on('data', (c) => (body += c))
    req.on('end', () => { res.writeHead(200, { 'x-inner': '1' }); res.end(`echo ${req.method} ${req.url} ${body}`) })
  })
  await new Promise((r) => inner.listen(0, r))
  const face = await plcFace({ port: 0, inner: inner.address().port })
  const base = `http://127.0.0.1:${face.address().port}`
  try {
    const doc = await (await fetch(`${base}/${DID}`)).json()
    assert.equal(doc.verificationMethod[0].type, 'Multikey')
    assert.equal((await (await fetch(`${base}/${DID}/data`)).json()).did, DID)
    const gone = await fetch(`${base}/did:plc:aaaaaaaaaaaaaaaaaaaaaaaa`)
    assert.equal(gone.status, 404)
    const post = await fetch(`${base}/${DID}`, { method: 'POST', body: 'op' })
    assert.equal(post.headers.get('x-inner'), '1')
    assert.equal(await post.text(), `echo POST /${DID} op`)
    assert.equal(await (await fetch(`${base}/_health`)).text(), 'echo GET /_health ')
  } finally {
    face.close(); inner.close()
  }
})
