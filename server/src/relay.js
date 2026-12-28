import { Buffer } from 'node:buffer'
import crypto from 'node:crypto'
import http from 'node:http'
import net from 'node:net'
import process from 'node:process'
import { WebSocketServer } from 'ws'

import { RelationshipStore } from './store.js'

const AUTH_DEADLINE_MS = 15_000
const AUTH_FAILURE_LIMIT = 8
const AUTH_BAN_MS = 5 * 60_000
const AUTH_FAILURE_RETENTION_MS = 10 * 60_000
const CONNECTION_BUCKET_RETENTION_MS = 10 * 60_000
const MAX_VIOLATIONS = 5
const MAX_STAT_VALUE = 1_000_000_000_000
const EMPTY_STATS = () => ({ key_presses: 0, mouse_clicks: 0, active_sec: 0 })

export const DEFAULT_LIMITS = Object.freeze({
  maxRooms: 500,
  maxClientsPerRoom: 50,
  maxPayloadBytes: 64 * 1024,
  messagesPerSecond: 10,
  messageBurst: 30,
  connectionsPerMinute: 30,
  connectionBurst: 30,
  maxConnections: 10_000,
  maxPendingConnections: 500,
  clientTimeoutMs: 30_000,
  cleanupIntervalMs: 10_000,
  maxBufferedBytes: 1024 * 1024,
})

export class TokenBucket {
  constructor(capacity, refillPerSecond, clock = Date.now) {
    this.capacity = capacity
    this.refillPerMillisecond = refillPerSecond / 1000
    this.clock = clock
    this.tokens = capacity
    this.updatedAt = clock()
  }

  take(cost = 1) {
    const now = this.clock()
    const elapsed = Math.max(0, now - this.updatedAt)
    this.tokens = Math.min(this.capacity, this.tokens + elapsed * this.refillPerMillisecond)
    this.updatedAt = now
    if (this.tokens < cost) return false
    this.tokens -= cost
    return true
  }
}

function base64url(buffer) {
  return buffer.toString('base64url')
}

function decodeBase64url(value) {
  if (typeof value !== 'string' || !/^[\w-]+$/.test(value)) {
    throw new Error('无效的 base64url 数据')
  }
  const decoded = Buffer.from(value, 'base64url')
  if (base64url(decoded) !== value) throw new Error('base64url 数据不是规范编码')
  return decoded
}

function safeEqualText(left, right) {
  const leftDigest = crypto.createHash('sha256').update(left).digest()
  const rightDigest = crypto.createHash('sha256').update(right).digest()
  return crypto.timingSafeEqual(leftDigest, rightDigest)
}

export function authCanonical({
  challenge,
  deviceId,
  publicKey,
  roomId,
  roomSecret,
  nickname,
}) {
  const roomProof = base64url(crypto.createHash('sha256').update(roomSecret).digest())
  return [
    'bongocat-relay-auth-v2',
    challenge,
    deviceId,
    publicKey,
    roomId,
    roomProof,
    nickname,
  ].join('\n')
}

function deviceFingerprint(publicKeyBytes) {
  return crypto.createHash('sha256').update(publicKeyBytes).digest('hex')
}

function hasControlCharacter(value) {
  for (let index = 0; index < value.length; index += 1) {
    const code = value.charCodeAt(index)
    if (code <= 0x1F || code === 0x7F) return true
  }
  return false
}

function validText(value, maxCharacters, { allowEmpty = false } = {}) {
  if (typeof value !== 'string') return false
  if (!allowEmpty && value.length === 0) return false
  if (value.length > maxCharacters) return false
  return !hasControlCharacter(value)
}

function validIdentifier(value, maxLength = 128) {
  return validText(value, maxLength) && value.trim() === value
}

function validEmoji(value) {
  if (typeof value !== 'string' || value.length === 0 || value.length > 64) return false
  if (hasControlCharacter(value)) return false
  const length = Array.from(value).length
  return length > 0 && length <= 16
}

function parseStats(value) {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return undefined
  const result = {
    key_presses: value.key_presses,
    mouse_clicks: value.mouse_clicks,
    active_sec: value.active_sec,
  }
  for (const amount of Object.values(result)) {
    if (!Number.isSafeInteger(amount) || amount < 0 || amount > MAX_STAT_VALUE) return undefined
  }
  return result
}

export function resolveClientIp(request, trustProxyHops = 0) {
  const socketIp = request.socket?.remoteAddress ?? 'unknown'
  if (!Number.isInteger(trustProxyHops) || trustProxyHops <= 0) return socketIp

  const forwarded = request.headers?.['x-forwarded-for']
  if (typeof forwarded !== 'string') return socketIp
  const addresses = forwarded.split(',').map(value => value.trim())
  const candidate = addresses[addresses.length - trustProxyHops]
  return candidate && net.isIP(candidate) > 0 ? candidate : socketIp
}

function requestIsTls(req, trustProxy = false) {
  if (req.socket?.encrypted) return true
  if (!trustProxy) return false
  const forwarded = req.headers['x-forwarded-proto']
  if (typeof forwarded !== 'string') return false
  const protocols = forwarded.split(',')
  return protocols[protocols.length - 1].trim().toLowerCase() === 'https'
}

function sendSerialized(ws, payload) {
  if (ws.readyState !== ws.OPEN) return false
  try {
    const bufferedBytes = Number(ws.bufferedAmount) || 0
    if (
      Number.isFinite(ws.maxBufferedBytes)
      && ws.maxBufferedBytes > 0
      && bufferedBytes + Buffer.byteLength(payload) > ws.maxBufferedBytes
    ) {
      ws.terminate()
      return false
    }
    ws.send(payload)
    return true
  } catch {
    return false
  }
}

export function safeSend(ws, message) {
  if (ws.readyState !== ws.OPEN) return false
  try {
    return sendSerialized(ws, JSON.stringify(message))
  } catch {
    return false
  }
}

function closeSocket(ws, code, reason) {
  if (ws.readyState !== ws.OPEN) {
    if (ws.readyState !== ws.CLOSED) ws.terminate()
    return
  }
  try {
    ws.close(code, reason)
  } catch {
    ws.terminate()
  }
}

export class RelayServer {
  constructor(options = {}) {
    this.limits = { ...DEFAULT_LIMITS, ...(options.limits ?? {}) }
    this.clock = options.clock ?? Date.now
    this.requireTls = options.requireTls ?? false
    this.quiet = options.quiet ?? true
    this.trustProxyHops = Number.isInteger(options.trustProxyHops) && options.trustProxyHops > 0
      ? options.trustProxyHops
      : 0
    this.store = new RelationshipStore(options.dataFile, {
      clock: this.clock,
      flushDelayMs: options.persistenceDelayMs,
      onPersistenceError: error => this.#log('relationship persistence failed', error.message),
    })
    this.rooms = new Map()
    this.sessions = new Set()
    this.sessionsByDevice = new Map()
    this.authenticatedSessions = 0
    this.connectionsByIp = new Map()
    this.authFailures = new Map()

    this.httpServer = http.createServer((request, response) => {
      let url
      try {
        url = new URL(request.url || '/', 'http://localhost')
      } catch {
        response.writeHead(400, { 'content-type': 'text/plain; charset=utf-8' })
        response.end('bad request')
        return
      }
      if (url.pathname === '/health') {
        response.writeHead(200, { 'content-type': 'application/json', 'cache-control': 'no-store' })
        response.end(JSON.stringify({
          ok: true,
          protocol: 2,
          rooms: this.rooms.size,
          clients: this.authenticatedSessions,
        }))
        return
      }
      response.writeHead(404, { 'content-type': 'text/plain; charset=utf-8' })
      response.end('not found')
    })

    this.wss = new WebSocketServer({
      server: this.httpServer,
      path: '/ws',
      maxPayload: this.limits.maxPayloadBytes,
      verifyClient: (info, done) => {
        if (this.requireTls && !requestIsTls(info.req, this.trustProxyHops > 0)) {
          done(false, 426, 'TLS required')
          return
        }
        if (this.sessions.size >= this.limits.maxConnections) {
          done(false, 503, 'Connection limit reached')
          return
        }
        const pendingConnections = this.sessions.size - this.authenticatedSessions
        if (pendingConnections >= this.limits.maxPendingConnections) {
          done(false, 503, 'Pending connection limit reached')
          return
        }
        done(true)
      },
    })
    this.wss.on('connection', (ws, request) => this.#acceptSocket(ws, request))

    this.cleanupTimer = setInterval(
      () => this.#cleanup(),
      this.limits.cleanupIntervalMs,
    )
    this.cleanupTimer.unref?.()
  }

  listen(port = 0, host = '127.0.0.1') {
    return new Promise((resolve, reject) => {
      const onError = error => reject(error)
      this.httpServer.once('error', onError)
      this.httpServer.listen(port, host, () => {
        this.httpServer.off('error', onError)
        const address = this.httpServer.address()
        resolve(address)
      })
    })
  }

  address() {
    return this.httpServer.address()
  }

  async close() {
    clearInterval(this.cleanupTimer)
    for (const ws of this.wss.clients) ws.terminate()
    await new Promise(resolve => this.wss.close(() => resolve()))
    if (this.httpServer.listening) {
      await new Promise(resolve => this.httpServer.close(() => resolve()))
    }
    await this.store.close()
  }

  #log(...values) {
    if (!this.quiet) process.stdout.write(`[relay] ${values.join(' ')}\n`)
  }

  #acceptSocket(ws, request) {
    const ip = resolveClientIp(request, this.trustProxyHops)
    ws.maxBufferedBytes = this.limits.maxBufferedBytes
    const banUntil = this.authFailures.get(ip)?.banUntil ?? 0
    if (banUntil > this.clock()) {
      safeSend(ws, { type: 'error', code: 'RATE_LIMITED', message: '认证失败次数过多，请稍后再试' })
      closeSocket(ws, 4429, 'authentication rate limit')
      return
    }

    let connectionBucket = this.connectionsByIp.get(ip)
    if (!connectionBucket) {
      connectionBucket = new TokenBucket(
        this.limits.connectionBurst,
        this.limits.connectionsPerMinute / 60,
        this.clock,
      )
      this.connectionsByIp.set(ip, connectionBucket)
    }
    if (!connectionBucket.take()) {
      safeSend(ws, { type: 'error', code: 'RATE_LIMITED', message: '连接过于频繁' })
      closeSocket(ws, 4429, 'connection rate limit')
      return
    }

    const url = new URL(request.url || '/ws', 'http://localhost')
    const version = url.searchParams.get('v')
    const session = {
      ws,
      ip,
      version: version === '2' ? 2 : 1,
      authenticated: false,
      identityVerified: false,
      clientId: null,
      deviceId: null,
      nickname: null,
      roomId: null,
      connectedAt: this.clock(),
      updatedAt: this.clock(),
      lastStats: null,
      challenge: null,
      challengeExpiresAt: 0,
      violations: 0,
      authTimer: null,
      joinedRoom: false,
      bucket: new TokenBucket(
        this.limits.messageBurst,
        this.limits.messagesPerSecond,
        this.clock,
      ),
    }
    this.sessions.add(session)

    ws.on('message', raw => this.#onMessage(session, raw))
    ws.on('close', () => this.#removeSession(session))
    ws.on('error', () => this.#removeSession(session))

    if (version === '2') {
      this.#beginV2(session)
    } else if (url.searchParams.has('roomId') || url.searchParams.has('roomSecret')) {
      this.#joinLegacy(session, url)
    } else {
      this.#protocolError(session, 'VERSION_REQUIRED', '必须声明协议版本 v=2，或使用旧版房间参数', true)
    }
  }

  #beginV2(session) {
    session.challenge = base64url(crypto.randomBytes(32))
    session.challengeExpiresAt = this.clock() + AUTH_DEADLINE_MS
    safeSend(session.ws, {
      type: 'challenge',
      version: 2,
      challenge: session.challenge,
      expiresAt: Math.floor(session.challengeExpiresAt / 1000),
    })
    session.authTimer = setTimeout(() => {
      if (!session.authenticated) {
        safeSend(session.ws, { type: 'error', code: 'AUTH_TIMEOUT', message: '身份认证超时' })
        closeSocket(session.ws, 4401, 'authentication timeout')
      }
    }, AUTH_DEADLINE_MS + 500)
    session.authTimer.unref?.()
  }

  #joinLegacy(session, url) {
    const roomId = url.searchParams.get('roomId') ?? ''
    const roomSecret = url.searchParams.get('roomSecret') ?? ''
    const nickname = url.searchParams.get('nickname') || 'anonymous'
    if (!validIdentifier(roomId) || !validText(roomSecret, 256) || !validText(nickname, 64)) {
      this.#protocolError(session, 'INVALID_JOIN', '旧版房间参数无效', true)
      return
    }

    let room
    try {
      room = this.#getOrCreateRoom(roomId, roomSecret)
    } catch (error) {
      this.#protocolError(session, 'JOIN_FAILED', error.message, true)
      return
    }
    if (room.clients.size >= this.limits.maxClientsPerRoom) {
      this.#protocolError(session, 'ROOM_FULL', '房间人数已满', true)
      return
    }

    // Legacy clients may claim any clientId in their URL. The server discards
    // that claim and assigns a fresh, unguessable identity for this bridge.
    const clientId = crypto.randomUUID()
    this.#joinRoom(session, {
      room,
      clientId,
      nickname,
      identityVerified: false,
    })
    const welcome = {
      type: 'welcome',
      protocolVersion: 1,
      clientId,
      roomId,
      serverTime: Math.floor(this.clock() / 1000),
      identityVerified: false,
      warning: 'v1 仅由房间口令授权，客户端升级后将使用设备身份认证',
    }
    safeSend(session.ws, welcome)
    this.#broadcastRoom(roomId)
  }

  #authenticate(session, payload) {
    if (session.authenticated || !session.challenge) {
      this.#protocolError(session, 'BAD_STATE', '当前连接不能再次认证', true)
      return
    }
    if (payload.version !== 2) {
      this.#authenticationFailed(session, '协议版本不兼容')
      return
    }
    if (this.clock() > session.challengeExpiresAt) {
      this.#authenticationFailed(session, '认证挑战已过期')
      return
    }
    if (
      !validIdentifier(payload.deviceId, 64)
      || !validIdentifier(payload.publicKey, 64)
      || !validIdentifier(payload.roomId)
      || !validText(payload.roomSecret, 256)
      || !validText(payload.nickname, 64)
      || !validIdentifier(payload.signature, 128)
    ) {
      this.#authenticationFailed(session, '认证字段无效')
      return
    }

    let publicKeyBytes
    let signature
    try {
      publicKeyBytes = decodeBase64url(payload.publicKey)
      signature = decodeBase64url(payload.signature)
    } catch {
      this.#authenticationFailed(session, '公钥或签名格式无效')
      return
    }
    if (publicKeyBytes.length !== 32 || signature.length !== 64) {
      this.#authenticationFailed(session, '公钥或签名长度无效')
      return
    }

    const fingerprint = deviceFingerprint(publicKeyBytes)
    if (!safeEqualText(fingerprint, payload.deviceId)) {
      this.#authenticationFailed(session, '设备编号与公钥不一致')
      return
    }

    let verified = false
    try {
      const publicKey = crypto.createPublicKey({
        key: {
          kty: 'OKP',
          crv: 'Ed25519',
          x: payload.publicKey,
        },
        format: 'jwk',
      })
      const canonical = authCanonical({
        challenge: session.challenge,
        deviceId: payload.deviceId,
        publicKey: payload.publicKey,
        roomId: payload.roomId,
        roomSecret: payload.roomSecret,
        nickname: payload.nickname,
      })
      verified = crypto.verify(null, Buffer.from(canonical, 'utf8'), publicKey, signature)
    } catch {
      verified = false
    }
    if (!verified) {
      this.#authenticationFailed(session, '设备签名验证失败')
      return
    }

    try {
      this.store.registerDevice(payload.deviceId, payload.publicKey, payload.nickname)
    } catch (error) {
      this.#authenticationFailed(session, error.message)
      return
    }

    let room
    try {
      room = this.#getOrCreateRoom(payload.roomId, payload.roomSecret)
    } catch (error) {
      this.#authenticationFailed(session, error.message)
      return
    }
    const replacing = room.clients.get(payload.deviceId)
    if (!replacing && room.clients.size >= this.limits.maxClientsPerRoom) {
      this.#authenticationFailed(session, '房间人数已满')
      return
    }
    if (replacing && replacing.ws !== session.ws) {
      closeSocket(replacing.ws, 4000, 'replaced by authenticated device')
    }

    for (const peer of room.clients.values()) {
      if (
        peer.identityVerified
        && peer.deviceId
        && !this.store.isBlocked(payload.deviceId, peer.deviceId)
      ) {
        this.store.rememberFriends(payload.deviceId, peer.deviceId)
      }
    }

    session.authenticated = true
    session.identityVerified = true
    session.deviceId = payload.deviceId
    session.nickname = payload.nickname
    session.challenge = null
    session.authFailures = 0
    this.authFailures.delete(session.ip)
    clearTimeout(session.authTimer)

    this.#joinRoom(session, {
      room,
      clientId: payload.deviceId,
      nickname: payload.nickname,
      identityVerified: true,
    })
    safeSend(session.ws, {
      type: 'welcome',
      version: 2,
      protocolVersion: 2,
      clientId: payload.deviceId,
      deviceId: payload.deviceId,
      roomId: payload.roomId,
      serverTime: Math.floor(this.clock() / 1000),
      identityVerified: true,
    })
    safeSend(session.ws, {
      type: 'friends_update',
      relationship: this.store.relationship(payload.deviceId),
    })
    this.#broadcastRoom(payload.roomId)
    this.#log('authenticated device', payload.deviceId, 'joined room', payload.roomId)
  }

  #authenticationFailed(session, message) {
    const failures = this.authFailures.get(session.ip) ?? { count: 0, banUntil: 0, lastFailureAt: 0 }
    failures.count++
    failures.lastFailureAt = this.clock()
    if (failures.count >= AUTH_FAILURE_LIMIT) {
      failures.banUntil = this.clock() + AUTH_BAN_MS
      failures.count = 0
    }
    this.authFailures.set(session.ip, failures)
    safeSend(session.ws, { type: 'error', code: 'AUTH_FAILED', message })
    closeSocket(session.ws, 4403, 'authentication failed')
  }

  #getOrCreateRoom(roomId, roomSecret) {
    let room = this.rooms.get(roomId)
    if (!room) {
      if (this.rooms.size >= this.limits.maxRooms) throw new Error('服务器房间数量已达上限')
      room = {
        id: roomId,
        secret: roomSecret,
        secretDigest: crypto.createHash('sha256').update(roomSecret).digest(),
        clients: new Map(),
      }
      this.rooms.set(roomId, room)
      return room
    }
    const candidate = crypto.createHash('sha256').update(roomSecret).digest()
    if (!crypto.timingSafeEqual(candidate, room.secretDigest)) {
      throw new Error('房间口令不正确')
    }
    return room
  }

  #joinRoom(session, { room, clientId, nickname, identityVerified }) {
    session.authenticated = true
    session.clientId = clientId
    session.deviceId = identityVerified ? clientId : null
    session.nickname = nickname
    session.roomId = room.id
    session.identityVerified = identityVerified
    session.connectedAt = this.clock()
    session.updatedAt = this.clock()
    session.room = room
    session.joinedRoom = true
    this.authenticatedSessions += 1
    room.clients.set(clientId, session)
    if (identityVerified) this.#trackDeviceSession(session)
  }

  #trackDeviceSession(session) {
    if (!session.deviceId) return
    let deviceSessions = this.sessionsByDevice.get(session.deviceId)
    if (!deviceSessions) {
      deviceSessions = new Set()
      this.sessionsByDevice.set(session.deviceId, deviceSessions)
    }
    deviceSessions.add(session)
  }

  #untrackDeviceSession(session) {
    if (!session.deviceId) return
    const deviceSessions = this.sessionsByDevice.get(session.deviceId)
    if (!deviceSessions) return
    deviceSessions.delete(session)
    if (deviceSessions.size === 0) this.sessionsByDevice.delete(session.deviceId)
  }

  #onMessage(session, raw) {
    if (!session.bucket.take()) {
      safeSend(session.ws, { type: 'error', code: 'RATE_LIMITED', message: '消息发送过于频繁' })
      closeSocket(session.ws, 4429, 'message rate limit')
      return
    }

    let payload
    try {
      payload = JSON.parse(raw.toString('utf8'))
    } catch {
      this.#protocolError(session, 'BAD_JSON', '消息不是有效 JSON')
      return
    }
    if (!payload || typeof payload !== 'object' || Array.isArray(payload) || typeof payload.type !== 'string') {
      this.#protocolError(session, 'BAD_PAYLOAD', '消息结构无效')
      return
    }
    if (payload.type.length > 64) {
      this.#protocolError(session, 'BAD_PAYLOAD', '消息类型过长', true)
      return
    }
    if (!session.authenticated) {
      if (payload.type !== 'authenticate') {
        this.#protocolError(session, 'AUTH_REQUIRED', '必须先完成身份认证', true)
        return
      }
      this.#authenticate(session, payload)
      return
    }
    if (payload.version !== undefined && payload.version !== 2 && session.identityVerified) {
      this.#protocolError(session, 'VERSION_MISMATCH', '消息协议版本不兼容', true)
      return
    }

    switch (payload.type) {
      case 'heartbeat':
        session.updatedAt = this.clock()
        safeSend(session.ws, { type: 'heartbeat_ack', ts: Math.floor(this.clock() / 1000) })
        break
      case 'push_stats':
        this.#handleStats(session, payload)
        break
      case 'reaction':
        this.#handleReaction(session, payload)
        break
      case 'friend_request':
      case 'friend_accept':
      case 'friend_remove':
      case 'block_device':
      case 'unblock_device':
        void this.#handleRelationship(session, payload)
        break
      default:
        this.#protocolError(session, 'UNKNOWN_TYPE', `不支持的消息类型: ${payload.type}`)
    }
  }

  #handleStats(session, payload) {
    const today = parseStats(payload.today)
    if (!today) {
      this.#protocolError(session, 'BAD_STATS', '统计数据必须是非负有限整数')
      return
    }
    session.lastStats = { today, receivedAt: this.clock() }
    session.updatedAt = this.clock()
    const room = session.room
    for (const peer of room.clients.values()) {
      if (peer === session) continue
      if (
        session.deviceId
        && peer.deviceId
        && this.store.isBlocked(session.deviceId, peer.deviceId)
      ) {
        continue
      }
      safeSend(peer.ws, {
        type: 'peer_stats',
        clientId: session.clientId,
        deviceId: session.deviceId,
        nickname: session.nickname,
        today,
        ts: Math.floor(this.clock() / 1000),
      })
    }
    safeSend(session.ws, { type: 'push_stats_ack', ts: Math.floor(this.clock() / 1000) })
  }

  #handleReaction(session, payload) {
    const targetId = payload.to_client_id ?? payload.toClientId
    if (!validIdentifier(targetId, 64)) {
      this.#protocolError(session, 'BAD_REACTION', '目标设备编号无效')
      return
    }
    if (!validEmoji(payload.emoji)) {
      this.#protocolError(session, 'BAD_REACTION', '表情内容无效')
      return
    }
    if (targetId === session.clientId) {
      safeSend(session.ws, { type: 'error', code: 'SELF_REACTION', message: '不能给自己发送表情' })
      return
    }
    const target = session.room?.clients.get(targetId)
    if (!target) {
      safeSend(session.ws, { type: 'error', code: 'TO_NOT_FOUND', message: '目标设备不在线' })
      return
    }
    if (
      session.identityVerified
      && target.identityVerified
      && session.deviceId
      && target.deviceId
      && (
        this.store.isBlocked(session.deviceId, target.deviceId)
        || !this.store.areFriends(session.deviceId, target.deviceId)
      )
    ) {
      this.#protocolError(session, 'NOT_FRIEND', '只能向已授权的好友发送表情')
      return
    }

    session.updatedAt = this.clock()
    // Sender fields supplied by the client are intentionally ignored.
    safeSend(target.ws, {
      type: 'reaction',
      from_client_id: session.clientId,
      from_nickname: session.nickname,
      to_client_id: target.clientId,
      emoji: payload.emoji,
      ts: Math.floor(this.clock() / 1000),
    })
    safeSend(session.ws, { type: 'reaction_ack', ts: Math.floor(this.clock() / 1000) })
  }

  async #handleRelationship(session, payload) {
    if (!session.identityVerified || !session.deviceId) {
      safeSend(session.ws, {
        type: 'error',
        code: 'IDENTITY_REQUIRED',
        message: '旧版连接不能修改好友或拉黑关系',
      })
      return
    }
    const actor = session.deviceId
    const target = payload.deviceId ?? payload.targetDeviceId
    if (!validIdentifier(target, 64)) {
      this.#protocolError(session, 'BAD_RELATIONSHIP', '目标设备编号无效')
      return
    }

    try {
      let notify = []
      switch (payload.type) {
        case 'friend_request':
          this.store.requestFriend(actor, target)
          notify = [actor, target]
          break
        case 'friend_accept':
          this.store.acceptFriend(actor, target)
          notify = [actor, target]
          break
        case 'friend_remove':
          this.store.removeFriend(actor, target)
          notify = [actor, target]
          break
        case 'block_device':
          this.store.block(actor, target)
          notify = [actor, target]
          break
        case 'unblock_device':
          this.store.unblock(actor, target)
          notify = [actor]
          break
      }
      await this.store.flush()
      for (const deviceId of new Set(notify)) {
        this.#notifyRelationship(deviceId)
      }
      safeSend(session.ws, { type: 'relationship_ack', action: payload.type })
    } catch (error) {
      safeSend(session.ws, { type: 'error', code: 'RELATIONSHIP_FAILED', message: error.message })
    }
  }

  #notifyRelationship(deviceId) {
    const deviceSessions = this.sessionsByDevice.get(deviceId)
    if (!deviceSessions) return
    for (const session of deviceSessions) {
      safeSend(session.ws, {
        type: 'friends_update',
        relationship: this.store.relationship(deviceId),
      })
    }
  }

  #protocolError(session, code, message, close = false) {
    safeSend(session.ws, { type: 'error', code, message })
    session.violations++
    if (close || session.violations >= MAX_VIOLATIONS) {
      closeSocket(session.ws, 4408, 'protocol violation')
    }
  }

  #broadcastRoom(roomId) {
    const room = this.rooms.get(roomId)
    if (!room) return
    const now = this.clock()
    const clients = [...room.clients.values()]
    const peersByClient = new Map(clients.map(client => [
      client,
      JSON.stringify({
        clientId: client.clientId,
        deviceId: client.deviceId,
        nickname: client.nickname,
        identityVerified: client.identityVerified,
        online: now - client.updatedAt <= this.limits.clientTimeoutMs,
        today: client.lastStats?.today ?? EMPTY_STATS(),
        lastSeenAt: Math.floor(client.updatedAt / 1000),
        connectedAt: Math.floor(client.connectedAt / 1000),
      }),
    ]))
    const roomIdJson = JSON.stringify(roomId)
    const timestamp = Math.floor(now / 1000)
    const blockedPeers = new Map()
    for (let leftIndex = 0; leftIndex < clients.length; leftIndex += 1) {
      const left = clients[leftIndex]
      if (!left.deviceId) continue
      for (let rightIndex = leftIndex + 1; rightIndex < clients.length; rightIndex += 1) {
        const right = clients[rightIndex]
        if (!right.deviceId || !this.store.isBlocked(left.deviceId, right.deviceId)) continue
        if (!blockedPeers.has(left.deviceId)) blockedPeers.set(left.deviceId, new Set())
        if (!blockedPeers.has(right.deviceId)) blockedPeers.set(right.deviceId, new Set())
        blockedPeers.get(left.deviceId).add(right)
        blockedPeers.get(right.deviceId).add(left)
      }
    }
    for (const recipient of room.clients.values()) {
      const blocked = blockedPeers.get(recipient.deviceId)
      const peers = []
      for (const client of clients) {
        if (client === recipient || blocked?.has(client)) continue
        peers.push(peersByClient.get(client))
      }
      sendSerialized(
        recipient.ws,
        `{"type":"peers_update","version":${recipient.version},"roomId":${roomIdJson},"peers":[${peers.join(',')}],"ts":${timestamp}}`,
      )
    }
  }

  #removeSession(session, { broadcast = true } = {}) {
    clearTimeout(session.authTimer)
    this.#untrackDeviceSession(session)
    if (session.joinedRoom) {
      this.authenticatedSessions -= 1
      session.joinedRoom = false
    }
    if (!session.room || !session.clientId) {
      this.sessions.delete(session)
      return
    }
    const room = session.room
    if (room.clients.get(session.clientId) === session) {
      room.clients.delete(session.clientId)
      if (room.clients.size === 0) {
        this.rooms.delete(room.id)
      } else if (broadcast) {
        this.#broadcastRoom(room.id)
      }
    }
    this.sessions.delete(session)
    return room
  }

  #cleanup() {
    const threshold = this.clock() - this.limits.clientTimeoutMs
    const affectedRooms = new Set()
    for (const session of [...this.sessions]) {
      if (session.updatedAt < threshold) {
        safeSend(session.ws, { type: 'error', code: 'HEARTBEAT_TIMEOUT', message: '连接心跳超时' })
        closeSocket(session.ws, 4001, 'heartbeat timeout')
        const room = this.#removeSession(session, { broadcast: false })
        if (room && this.rooms.get(room.id) === room && room.clients.size > 0) {
          affectedRooms.add(room)
        }
      }
    }
    for (const room of affectedRooms) this.#broadcastRoom(room.id)
    for (const [ip, bucket] of this.connectionsByIp) {
      if (this.clock() - bucket.updatedAt > CONNECTION_BUCKET_RETENTION_MS) {
        this.connectionsByIp.delete(ip)
      }
    }
    for (const [ip, failures] of this.authFailures) {
      const banExpired = failures.banUntil > 0 && failures.banUntil < this.clock()
      const failuresExpired = failures.banUntil === 0
        && this.clock() - failures.lastFailureAt > AUTH_FAILURE_RETENTION_MS
      if (banExpired || failuresExpired) {
        this.authFailures.delete(ip)
      }
    }
  }
}

export function createRelayServer(options) {
  return new RelayServer(options)
}
