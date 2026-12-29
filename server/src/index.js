import path from 'node:path'
import process from 'node:process'

import { createRelayServer, DEFAULT_LIMITS } from './relay.js'

const port = Number(process.env.PORT || 3721)
const host = process.env.HOST || '0.0.0.0'
const dataFile = path.resolve(process.env.DATA_FILE || 'data/relationships.json')
const numberFromEnvironment = (name, fallback, minimum = 1) => {
  const value = Number(process.env[name])
  return Number.isFinite(value) && value >= minimum ? value : fallback
}

const server = createRelayServer({
  dataFile,
  requireTls: process.env.REQUIRE_TLS === '1',
  quiet: false,
  limits: {
    maxRooms: numberFromEnvironment('MAX_ROOMS', DEFAULT_LIMITS.maxRooms),
    maxClientsPerRoom: numberFromEnvironment('MAX_CLIENTS_PER_ROOM', DEFAULT_LIMITS.maxClientsPerRoom),
    maxPayloadBytes: numberFromEnvironment('MAX_PAYLOAD_BYTES', DEFAULT_LIMITS.maxPayloadBytes, 1024),
    messagesPerSecond: numberFromEnvironment('MESSAGES_PER_SECOND', DEFAULT_LIMITS.messagesPerSecond),
    messageBurst: numberFromEnvironment('MESSAGE_BURST', DEFAULT_LIMITS.messageBurst),
  },
})

try {
  await server.listen(port, host)
  const address = server.address()
  const displayHost = typeof address === 'object' && address ? address.address : host
  console.log(`bongocat-relay v2 listening on ${displayHost}:${port}`)
  if (server.requireTls) {
    console.log('TLS is required through a TLS reverse proxy (X-Forwarded-Proto: https)')
  }
}
catch (error) {
  console.error(`bongocat-relay failed to start: ${error.message}`)
  process.exitCode = 1
}

const shutdown = async () => {
  await server.close().catch(() => {})
  process.exit(0)
}

process.once('SIGINT', shutdown)
process.once('SIGTERM', shutdown)
