import crypto from 'node:crypto'
import http from 'node:http'
import process from 'node:process'
import { WebSocketServer } from 'ws'

const PORT = Number(process.env.PORT || 3721)
const CLEANUP_INTERVAL_MS = 10_000
const CLIENT_TIMEOUT_MS = 15_000
const MAX_ROOMS = Number(process.env.MAX_ROOMS || 500)
const MAX_CLIENTS_PER_ROOM = Number(process.env.MAX_CLIENTS_PER_ROOM || 50)

// Emoji reactions allowed between friends (adjust this list as needed)
const ALLOWED_REACTIONS = new Set(['❤️', '🤣', '🔥', '👏', '🎉', '👍', '😄'])

const rooms = new Map()

function now() {
  return Date.now()
}

function getOrCreateRoom(roomId, roomSecret) {
  let room = rooms.get(roomId)
  if (!room) {
    if (rooms.size >= MAX_ROOMS) {
      throw new Error('room limit reached')
    }
    room = { secret: roomSecret, clients: new Map() }
    rooms.set(roomId, room)
    return room
  }
  if (room.secret !== roomSecret) {
    throw new Error('room secret mismatch')
  }
  return room
}

function removeClient(client) {
  const room = client.roomId ? rooms.get(client.roomId) : undefined
  if (!room) return
  room.clients.delete(client.clientId)
  if (room.clients.size === 0) {
    rooms.delete(client.roomId)
  }
  broadcastRoomState(client.roomId)
}

function broadcastRoomState(roomId) {
  const room = rooms.get(roomId)
  if (!room) return
  for (const recipient of room.clients.values()) {
    const peers = Array.from(room.clients.values())
      .filter(c => c.clientId !== recipient.clientId)
      .map(c => ({
        clientId: c.clientId,
        nickname: c.nickname,
        online: true,
        today: c.lastStats?.today ?? { key_presses: 0, mouse_clicks: 0, active_sec: 0 },
        lastSeenAt: Math.floor(c.updatedAt / 1000),
        connectedAt: Math.floor(c.connectedAt / 1000),
      }))
    try {
      recipient.ws.send(JSON.stringify({ type: 'peers_update', roomId, peers, ts: Math.floor(now() / 1000) }))
    } catch {
      // ignore broken pipe
    }
  }
}

function sendJSON(ws, message) {
  try {
    ws.send(JSON.stringify(message))
  } catch {
    // ignore
  }
}

const server = http.createServer((req, res) => {
  const url = new URL(req.url, `http://${req.headers.host}`)
  if (url.pathname === '/health') {
    res.writeHead(200, { 'content-type': 'application/json' })
    res.end(JSON.stringify({ ok: true, uptime: process.uptime(), rooms: rooms.size }))
    return
  }
  res.writeHead(404)
  res.end('not found')
})

const wss = new WebSocketServer({ server, path: '/ws' })

wss.on('connection', (ws, req) => {
  console.log('[ws] new connection from', req.socket.remoteAddress);
  const url = new URL(req.url, `http://${req.headers.host}`)
  const roomId = url.searchParams.get('roomId') || ''
  const roomSecret = url.searchParams.get('roomSecret') || ''
  const clientId = url.searchParams.get('clientId') || crypto.randomUUID()
  const nickname = url.searchParams.get('nickname') || 'anonymous'

  if (!roomId || !roomSecret) {
    sendJSON(ws, { type: 'error', code: 'INVALID_JOIN', message: 'roomId and roomSecret are required' })
    ws.close(4401, 'auth required')
    return
  }

  let room
  try {
    room = getOrCreateRoom(roomId, roomSecret)
  } catch (error) {
    sendJSON(ws, { type: 'error', code: 'JOIN_FAILED', message: String(error) })
    ws.close(4403, 'join failed')
    return
  }

  if (room.clients.size >= MAX_CLIENTS_PER_ROOM) {
    sendJSON(ws, { type: 'error', code: 'ROOM_FULL', message: 'room client limit reached' })
    ws.close(4429, 'room full')
    return
  }

  const existing = room.clients.get(clientId)
  if (existing) {
    try {
      existing.ws.close(4000, 'replaced')
    } catch {
      // ignore
    }
  }

  const client = {
    ws,
    clientId,
    roomId,
    nickname,
    connectedAt: now(),
    updatedAt: now(),
    lastStats: null,
  }

  // Close any existing connection with the same nickname (ghost peer from reconnect)
  for (const [existingId, existing] of room.clients) {
    if (existingId !== clientId && existing.nickname === nickname) {
      console.log('[ws] closing ghost peer', existingId, 'nickname:', nickname);
      try { existing.ws.close(4000, 'replaced-by-same-nickname') } catch {}
      room.clients.delete(existingId);
    }
  }

  room.clients.set(clientId, client)
  console.log('[ws] client', clientId, 'joined room', roomId, '- room size:', room.clients.size);
  sendJSON(ws, {
    type: 'welcome',
    clientId,
    roomId,
    serverTime: Math.floor(now() / 1000),
    message: 'connected',
  })

  broadcastRoomState(roomId)

  ws.on('message', (raw) => {
    let payload
    try {
      payload = JSON.parse(String(raw))
    } catch {
      sendJSON(ws, { type: 'error', code: 'BAD_JSON', message: 'invalid json' })
      return
    }

    if (!payload || typeof payload !== 'object') {
      sendJSON(ws, { type: 'error', code: 'BAD_PAYLOAD', message: 'invalid payload' })
      return
    }

    if (payload.type === 'heartbeat') {
      client.updatedAt = now()
      sendJSON(ws, { type: 'heartbeat_ack', ts: Math.floor(now() / 1000) })
      return
    }

    if (payload.type === 'reaction') {
      const toClientId = String(payload.to_client_id || '')
      const fromClientId = String(payload.clientId || clientId)
      const emoji = String(payload.emoji || '')

      if (!ALLOWED_REACTIONS.has(emoji)) {
        sendJSON(ws, { type: 'error', code: 'BAD_REACTION', message: `invalid reaction: ${emoji}` })
        return
      }

      const room = rooms.get(roomId)
      if (!room || !room.clients.has(toClientId)) {
        sendJSON(ws, { type: 'error', code: 'TO_NOT_FOUND', message: 'target client not found' })
        return
      }
      if (toClientId === fromClientId) {
        sendJSON(ws, { type: 'error', code: 'SELF_REACTION', message: 'cannot send reaction to yourself' })
        return
      }

      const targetClient = room.clients.get(toClientId)
      if (!targetClient || !targetClient.ws) {
        sendJSON(ws, { type: 'error', code: 'TO_NOT_FOUND', message: 'target client not found' })
        return
      }

      client.updatedAt = now()
      sendJSON(targetClient.ws, {
        type: 'reaction',
        from_client_id: fromClientId,
        from_nickname: client.nickname,
        to_client_id: toClientId,
        emoji,
        ts: Math.floor(now() / 1000),
      })
      sendJSON(ws, { type: 'reaction_ack', ts: Math.floor(now() / 1000) })
      return
    }

    if (payload.type === 'push_stats') {
      if (!payload.today || typeof payload.today !== 'object') {
        sendJSON(ws, { type: 'error', code: 'BAD_STATS', message: 'today is required' })
        return
      }

      const today = {
        key_presses: Number(payload.today.key_presses || 0),
        mouse_clicks: Number(payload.today.mouse_clicks || 0),
        active_sec: Number(payload.today.active_sec || 0),
      }

      client.nickname = String(payload.nickname || client.nickname)
      client.updatedAt = now()
      client.lastStats = { today, receivedAt: now() }

      const room = rooms.get(roomId)
      if (room) {
        for (const peer of room.clients.values()) {
          if (peer.clientId === clientId) continue
          sendJSON(peer.ws, {
            type: 'peer_stats',
            clientId,
            nickname: client.nickname,
            today,
            ts: Math.floor(now() / 1000),
          })
        }
      }

      sendJSON(ws, { type: 'push_stats_ack', ts: Math.floor(now() / 1000) })
      broadcastRoomState(roomId)
      return
    }

    sendJSON(ws, { type: 'error', code: 'UNKNOWN_TYPE', message: `unsupported type: ${payload.type}` })
  })

  ws.on('close', (code, reason) => { console.log('[ws] client', clientId, 'disconnected code=', code); removeClient(client) })
  ws.on('error', (err) => {
    console.log('[ws] client', clientId, 'error:', err.message)
    // error is usually followed by close; removeClient is idempotent so safe to call again
    removeClient(client)
  })
})

setInterval(() => {
  const timeoutThreshold = now() - CLIENT_TIMEOUT_MS
  for (const [roomId, room] of rooms) {
    for (const client of room.clients.values()) {
      if (client.updatedAt < timeoutThreshold) {
        console.log('[cleanup] removing client', client.clientId, 'from room', client.roomId)
        try {
          client.ws.close(4001, 'heartbeat timeout')
        } catch {
          // ignore
        }
        removeClient(client)
      }
    }
    if (room.clients.size === 0) {
      console.log('[cleanup] deleting empty room', roomId)
      rooms.delete(roomId)
    }
  }
}, CLEANUP_INTERVAL_MS)

server.listen(PORT, () => {
  console.log(`bongocat-relay listening on :${PORT}`)
})


