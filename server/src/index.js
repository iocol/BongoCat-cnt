import path from 'node:path'
import process from 'node:process'

import { createRelayServer, DEFAULT_LIMITS } from './relay.js'

function numberFromEnvironment(name, fallback, minimum = 0, maximum = Number.MAX_SAFE_INTEGER) {
  const value = Number(process.env[name])
  return Number.isFinite(value) && value >= minimum && value <= maximum ? value : fallback
}

const port = numberFromEnvironment('PORT', 3721, 1, 65535)
const host = process.env.HOST || '127.0.0.1'
const dataFile = path.resolve(process.env.DATA_FILE || 'data/relationships.json')
const trustProxyHops = Math.floor(numberFromEnvironment('TRUST_PROXY_HOPS', 0))

async function main() {
  const server = createRelayServer({
    dataFile,
    persistenceDelayMs: numberFromEnvironment('PERSIST_DELAY_MS', 500),
    requireTls: process.env.REQUIRE_TLS === '1',
    trustProxyHops,
    quiet: false,
    limits: {
      maxRooms: numberFromEnvironment('MAX_ROOMS', DEFAULT_LIMITS.maxRooms, 1),
      maxClientsPerRoom: numberFromEnvironment('MAX_CLIENTS_PER_ROOM', DEFAULT_LIMITS.maxClientsPerRoom, 1),
      maxPayloadBytes: numberFromEnvironment('MAX_PAYLOAD_BYTES', DEFAULT_LIMITS.maxPayloadBytes, 1024),
      messagesPerSecond: numberFromEnvironment('MESSAGES_PER_SECOND', DEFAULT_LIMITS.messagesPerSecond, 1),
      messageBurst: numberFromEnvironment('MESSAGE_BURST', DEFAULT_LIMITS.messageBurst, 1),
      maxBufferedBytes: numberFromEnvironment('MAX_BUFFERED_BYTES', DEFAULT_LIMITS.maxBufferedBytes, 1024),
      maxConnections: numberFromEnvironment('MAX_CONNECTIONS', DEFAULT_LIMITS.maxConnections, 1),
      maxPendingConnections: numberFromEnvironment(
        'MAX_PENDING_CONNECTIONS',
        DEFAULT_LIMITS.maxPendingConnections,
        1,
      ),
    },
  })

  try {
    await server.listen(port, host)
  } catch (error) {
    process.stderr.write(`bongocat-relay failed to start: ${error.message}\n`)
    process.exitCode = 1
    return
  }

  const address = server.address()
  const displayHost = typeof address === 'object' && address ? address.address : host
  process.stdout.write(`bongocat-relay v2 listening on ${displayHost}:${port}\n`)
  if (server.requireTls) {
    process.stdout.write('TLS is required through a trusted TLS reverse proxy (X-Forwarded-Proto: https)\n')
  }
  if (server.trustProxyHops > 0) {
    process.stdout.write(`trusting ${server.trustProxyHops} reverse proxy hop(s) for forwarded headers\n`)
  }

  let closing = false
  const shutdown = async (signal) => {
    if (closing) return
    closing = true
    const forceExit = setTimeout(() => {
      process.stderr.write(`bongocat-relay did not stop cleanly after ${signal}, forcing exit\n`)
      process.exit(1)
    }, 10_000)
    forceExit.unref()
    try {
      await server.close()
      clearTimeout(forceExit)
      process.exit(0)
    } catch (error) {
      clearTimeout(forceExit)
      process.stderr.write(`bongocat-relay failed to stop cleanly: ${error.message}\n`)
      process.exit(1)
    }
  }

  process.once('SIGINT', () => void shutdown('SIGINT'))
  process.once('SIGTERM', () => void shutdown('SIGTERM'))
}

void main()
