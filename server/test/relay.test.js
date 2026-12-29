import assert from 'node:assert/strict'
import crypto from 'node:crypto'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'

import { WebSocket } from 'ws'

import {
  authCanonical,
  createRelayServer,
  TokenBucket,
} from '../src/relay.js'
import { RelationshipStore } from '../src/store.js'

class MessageClient {
  constructor(socket) {
    this.socket = socket
    this.queue = []
    this.waiters = []
    socket.on('message', (raw) => {
      const message = JSON.parse(raw.toString('utf8'))
      const waiterIndex = this.waiters.findIndex(waiter => waiter.predicate(message))
      if (waiterIndex >= 0) {
        const [waiter] = this.waiters.splice(waiterIndex, 1)
        clearTimeout(waiter.timer)
        waiter.resolve(message)
      }
      else {
        this.queue.push(message)
      }
    })
  }

  next(type, timeout = 3_000) {
    const predicate = typeof type === 'function' ? type : message => message.type === type
    const index = this.queue.findIndex(predicate)
    if (index >= 0) return Promise.resolve(this.queue.splice(index, 1)[0])

    return new Promise((resolve, reject) => {
      const waiter = {
        predicate,
        resolve,
        timer: setTimeout(() => {
          const index = this.waiters.indexOf(waiter)
          if (index >= 0) this.waiters.splice(index, 1)
          reject(new Error(`timed out waiting for ${String(type)}`))
        }, timeout),
      }
      this.waiters.push(waiter)
    })
  }

  send(payload) {
    this.socket.send(JSON.stringify(payload))
  }
}

function createIdentity() {
  const { publicKey, privateKey } = crypto.generateKeyPairSync('ed25519')
  const encodedPublic = publicKey.export({ format: 'jwk' }).x
  const publicBytes = Buffer.from(encodedPublic, 'base64url')
  return {
    privateKey,
    publicKey: encodedPublic,
    deviceId: crypto.createHash('sha256').update(publicBytes).digest('hex'),
  }
}

async function openSocket(url) {
  const socket = new WebSocket(url)
  const client = new MessageClient(socket)
  await new Promise((resolve, reject) => {
    socket.once('open', resolve)
    socket.once('error', reject)
  })
  return { socket, client }
}

async function authenticate(baseUrl, identity, roomId, roomSecret, nickname) {
  const { socket, client } = await openSocket(`${baseUrl}/ws?v=2`)
  const challenge = await client.next('challenge')
  const canonical = authCanonical({
    challenge: challenge.challenge,
    deviceId: identity.deviceId,
    publicKey: identity.publicKey,
    roomId,
    roomSecret,
    nickname,
  })
  const signature = crypto.sign(null, Buffer.from(canonical), identity.privateKey).toString('base64url')
  client.send({
    type: 'authenticate',
    version: 2,
    deviceId: identity.deviceId,
    publicKey: identity.publicKey,
    roomId,
    roomSecret,
    nickname,
    signature,
  })
  const welcome = await client.next('welcome')
  return { socket, client, welcome }
}

async function waitForClose(socket, timeout = 3_000) {
  return await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('timed out waiting for close')), timeout)
    socket.once('close', (code, reason) => {
      clearTimeout(timer)
      resolve({ code, reason: reason.toString() })
    })
  })
}

test('token bucket enforces burst and refills over time', () => {
  let now = 0
  const bucket = new TokenBucket(2, 1, () => now)
  assert.equal(bucket.take(), true)
  assert.equal(bucket.take(), true)
  assert.equal(bucket.take(), false)
  now = 1_000
  assert.equal(bucket.take(), true)
  assert.equal(bucket.take(), false)
})

test('canonical v2 authentication payload is fixed for cross-language verification', () => {
  const value = authCanonical({
    challenge: 'challenge-1',
    deviceId: 'device-1',
    publicKey: 'public-1',
    roomId: 'room-1',
    roomSecret: 'secret-1',
    nickname: 'Bongo',
  })
  assert.equal(value, [
    'bongocat-relay-auth-v2',
    'challenge-1',
    'device-1',
    'public-1',
    'room-1',
    '9-fDbkWOgOa2osZ9Cp7Am9cY2t17-o1r9uetUm5Gwvc',
    'Bongo',
  ].join('\n'))
})

test('server authenticates a stable device and rejects a forged public-key identity', async (t) => {
  const server = createRelayServer({ quiet: true })
  await server.listen(0)
  t.after(() => server.close())
  const address = server.address()
  const baseUrl = `ws://127.0.0.1:${address.port}`
  const identity = createIdentity()
  const connected = await authenticate(baseUrl, identity, 'room-a', 'secret-a', 'Alice')
  t.after(() => connected.socket.terminate())
  assert.equal(connected.welcome.clientId, identity.deviceId)
  assert.equal(connected.welcome.identityVerified, true)

  const impostor = await openSocket(`${baseUrl}/ws?v=2`)
  const challenge = await impostor.client.next('challenge')
  const publicKey = createIdentity().publicKey
  const canonical = authCanonical({
    challenge: challenge.challenge,
    deviceId: identity.deviceId,
    publicKey,
    roomId: 'room-a',
    roomSecret: 'secret-a',
    nickname: 'Mallory',
  })
  impostor.client.send({
    type: 'authenticate',
    version: 2,
    deviceId: identity.deviceId,
    publicKey,
    roomId: 'room-a',
    roomSecret: 'secret-a',
    nickname: 'Mallory',
    signature: crypto.sign(null, Buffer.from(canonical), createIdentity().privateKey).toString('base64url'),
  })
  const error = await impostor.client.next('error')
  assert.equal(error.code, 'AUTH_FAILED')
  assert.equal((await waitForClose(impostor.socket)).code, 4403)
})

test('server rejects a valid device identity with the wrong room secret', async (t) => {
  const server = createRelayServer({ quiet: true })
  await server.listen(0)
  t.after(() => server.close())
  const { port } = server.address()
  const baseUrl = `ws://127.0.0.1:${port}`
  const owner = await authenticate(
    baseUrl,
    createIdentity(),
    'private-room',
    'correct-code',
    'Owner',
  )
  t.after(() => owner.socket.terminate())
  const identity = createIdentity()
  const socket = await openSocket(`${baseUrl}/ws?v=2`)
  t.after(() => socket.socket.terminate())
  const challenge = await socket.client.next('challenge')
  const canonical = authCanonical({
    challenge: challenge.challenge,
    deviceId: identity.deviceId,
    publicKey: identity.publicKey,
    roomId: 'private-room',
    roomSecret: 'wrong-code',
    nickname: 'Intruder',
  })
  socket.client.send({
    type: 'authenticate',
    version: 2,
    deviceId: identity.deviceId,
    publicKey: identity.publicKey,
    roomId: 'private-room',
    roomSecret: 'wrong-code',
    nickname: 'Intruder',
    signature: crypto.sign(null, Buffer.from(canonical), identity.privateKey).toString('base64url'),
  })
  const error = await socket.client.next('error')
  assert.equal(error.code, 'AUTH_FAILED')
  assert.equal((await waitForClose(socket.socket)).code, 4403)
})

test('reaction sender is filled by the server and client supplied sender ids are ignored', async (t) => {
  const server = createRelayServer({ quiet: true })
  await server.listen(0)
  t.after(() => server.close())
  const { port } = server.address()
  const baseUrl = `ws://127.0.0.1:${port}`
  const alice = createIdentity()
  const bob = createIdentity()
  const bobClient = await authenticate(baseUrl, bob, 'friends', 'invite-code', 'Bob')
  const aliceClient = await authenticate(baseUrl, alice, 'friends', 'invite-code', 'Alice')
  t.after(() => {
    aliceClient.socket.terminate()
    bobClient.socket.terminate()
  })

  aliceClient.client.send({
    type: 'reaction',
    version: 2,
    to_client_id: bob.deviceId,
    emoji: '👍',
    clientId: bob.deviceId,
    from_client_id: bob.deviceId,
    fromClientId: bob.deviceId,
  })
  const reaction = await bobClient.client.next('reaction')
  assert.equal(reaction.from_client_id, alice.deviceId)
  assert.equal(reaction.from_nickname, 'Alice')
  assert.equal(reaction.to_client_id, bob.deviceId)
  assert.equal(reaction.emoji, '👍')
})

test('reaction combo and rhythm fields are sanitized and forwarded', async (t) => {
  const server = createRelayServer({ quiet: true })
  await server.listen(0)
  t.after(() => server.close())
  const { port } = server.address()
  const baseUrl = `ws://127.0.0.1:${port}`
  const alice = createIdentity()
  const bob = createIdentity()
  const bobClient = await authenticate(baseUrl, bob, 'friends-rhythm', 'invite-code', 'Bob')
  const aliceClient = await authenticate(baseUrl, alice, 'friends-rhythm', 'invite-code', 'Alice')
  t.after(() => {
    aliceClient.socket.terminate()
    bobClient.socket.terminate()
  })

  aliceClient.client.send({
    type: 'reaction',
    version: 2,
    to_client_id: bob.deviceId,
    emoji: '🐱',
    combo: 8,
    gap_ms: 180,
    rhythm_ms: [150, 150, 180, -5, 99999],
  })
  const reaction = await bobClient.client.next('reaction')
  assert.equal(reaction.combo, 8)
  assert.equal(reaction.gap_ms, 180)
  assert.deepEqual(reaction.rhythm_ms, [150, 150, 180])
})

test('legacy v1 joins remain available but the server ignores a claimed client id', async (t) => {
  const server = createRelayServer({ quiet: true })
  await server.listen(0)
  t.after(() => server.close())
  const { port } = server.address()
  const requestedId = 'forged-client-id'
  const legacy = await openSocket(
    `ws://127.0.0.1:${port}/ws?roomId=legacy&roomSecret=invite&nickname=Old&clientId=${requestedId}`,
  )
  t.after(() => legacy.socket.terminate())
  const welcome = await legacy.client.next('welcome')
  assert.notEqual(welcome.clientId, requestedId)
  assert.equal(welcome.identityVerified, false)
  assert.equal(welcome.protocolVersion, 1)
})

test('legacy and authenticated v2 clients can coexist during a gradual upgrade', async (t) => {
  const server = createRelayServer({ quiet: true })
  await server.listen(0)
  t.after(() => server.close())
  const { port } = server.address()
  const baseUrl = `ws://127.0.0.1:${port}`
  const modernIdentity = createIdentity()
  const modern = await authenticate(baseUrl, modernIdentity, 'shared-room', 'invite', 'Modern')
  const legacy = await openSocket(
    `${baseUrl}/ws?roomId=shared-room&roomSecret=invite&nickname=Legacy&clientId=forged`,
  )
  t.after(() => {
    modern.socket.terminate()
    legacy.socket.terminate()
  })

  const legacyWelcome = await legacy.client.next('welcome')
  assert.equal(legacyWelcome.identityVerified, false)
  const peersUpdate = await modern.client.next(message =>
    message.type === 'peers_update'
    && message.peers.some(peer => peer.clientId === legacyWelcome.clientId),
  )
  const legacyPeer = peersUpdate.peers.find(peer => peer.clientId === legacyWelcome.clientId)
  assert.equal(legacyPeer.identityVerified, false)
  assert.equal(legacyPeer.nickname, 'Legacy')

  legacy.client.send({
    type: 'push_stats',
    version: 1,
    today: { key_presses: 7, mouse_clicks: 3, active_sec: 9 },
  })
  await legacy.client.next('push_stats_ack')
  const peerStats = await modern.client.next(message =>
    message.type === 'peer_stats' && message.clientId === legacyWelcome.clientId,
  )
  assert.equal(peerStats.identityVerified, undefined)
  assert.deepEqual(peerStats.today, { key_presses: 7, mouse_clicks: 3, active_sec: 9 })
})

test('server rejects invalid statistics without replacing the last valid summary', async (t) => {
  const server = createRelayServer({ quiet: true })
  await server.listen(0)
  t.after(() => server.close())
  const { port } = server.address()
  const identity = createIdentity()
  const connected = await authenticate(`ws://127.0.0.1:${port}`, identity, 'stats', 'secret', 'Stat')
  t.after(() => connected.socket.terminate())
  connected.client.send({
    type: 'push_stats',
    version: 2,
    today: { key_presses: 12, mouse_clicks: 3, active_sec: 4 },
  })
  await connected.client.next('push_stats_ack')
  connected.client.send({
    type: 'push_stats',
    version: 2,
    today: { key_presses: -1, mouse_clicks: 0, active_sec: 0 },
  })
  const error = await connected.client.next('error')
  assert.equal(error.code, 'BAD_STATS')
  const room = server.rooms.get('stats')
  assert.deepEqual(room.clients.get(identity.deviceId).lastStats.today, {
    key_presses: 12,
    mouse_clicks: 3,
    active_sec: 4,
  })
})

test('message rate limit closes a burst with a retryable policy code', async (t) => {
  const server = createRelayServer({
    quiet: true,
    limits: { messageBurst: 2, messagesPerSecond: 0.001 },
  })
  await server.listen(0)
  t.after(() => server.close())
  const { port } = server.address()
  const identity = createIdentity()
  const connected = await authenticate(`ws://127.0.0.1:${port}`, identity, 'rate', 'secret', 'Rate')
  connected.client.send({ type: 'heartbeat', version: 2 })
  connected.client.send({ type: 'heartbeat', version: 2 })
  const error = await connected.client.next('error')
  assert.equal(error.code, 'RATE_LIMITED')
  assert.equal((await waitForClose(connected.socket)).code, 4429)
})

test('WebSocket payload over the configured maximum is rejected', async (t) => {
  const server = createRelayServer({
    quiet: true,
    limits: { maxPayloadBytes: 1024 },
  })
  await server.listen(0)
  t.after(() => server.close())
  const { port } = server.address()
  const connected = await openSocket(`ws://127.0.0.1:${port}/ws?v=2`)
  t.after(() => connected.socket.terminate())
  await connected.client.next('challenge')
  connected.socket.send('x'.repeat(2_048))
  const closed = await waitForClose(connected.socket)
  assert.equal(closed.code, 1009)
})

test('TLS-required mode rejects a plaintext WebSocket upgrade', async (t) => {
  const server = createRelayServer({ quiet: true, requireTls: true })
  await server.listen(0)
  t.after(() => server.close())
  const { port } = server.address()
  const socket = new WebSocket(`ws://127.0.0.1:${port}/ws?v=2`)
  const response = await new Promise((resolve, reject) => {
    socket.once('unexpected-response', (_request, value) => resolve(value))
    socket.once('error', reject)
  })
  assert.equal(response.statusCode, 426)
  socket.terminate()
})

test('blocking a device is symmetric and relationships survive a server restart', async (t) => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'bongocat-relay-store-'))
  const file = path.join(directory, 'relationships.json')
  const alice = createIdentity()
  const bob = createIdentity()
  const store = new RelationshipStore(file)
  store.registerDevice(alice.deviceId, alice.publicKey, 'Alice')
  store.registerDevice(bob.deviceId, bob.publicKey, 'Bob')
  store.rememberFriends(alice.deviceId, bob.deviceId)
  assert.equal(store.areFriends(alice.deviceId, bob.deviceId), true)
  store.block(alice.deviceId, bob.deviceId)
  assert.equal(store.isBlocked(bob.deviceId, alice.deviceId), true)
  assert.equal(store.areFriends(bob.deviceId, alice.deviceId), false)

  const reopened = new RelationshipStore(file)
  assert.equal(reopened.isBlocked(bob.deviceId, alice.deviceId), true)
  assert.equal(reopened.areFriends(bob.deviceId, alice.deviceId), false)
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }))
})

test('friend invitations persist at both ends and can be accepted', (t) => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'bongocat-relay-invite-'))
  const file = path.join(directory, 'relationships.json')
  const alice = createIdentity()
  const bob = createIdentity()
  const store = new RelationshipStore(file)
  store.registerDevice(alice.deviceId, alice.publicKey, 'Alice')
  store.registerDevice(bob.deviceId, bob.publicKey, 'Bob')
  assert.equal(store.requestFriend(alice.deviceId, bob.deviceId), true)
  assert.deepEqual(store.relationship(bob.deviceId).incomingInvites, [alice.deviceId])

  const reopened = new RelationshipStore(file)
  assert.equal(reopened.acceptFriend(bob.deviceId, alice.deviceId), true)
  assert.equal(reopened.areFriends(alice.deviceId, bob.deviceId), true)
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }))
})
