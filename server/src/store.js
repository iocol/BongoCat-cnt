import { Buffer } from 'node:buffer'
import crypto from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import process from 'node:process'

function EMPTY_STATE() {
  return {
    version: 1,
    devices: {},
    relationships: {},
  }
}
const DEFAULT_FLUSH_DELAY_MS = 500
const RETRY_FLUSH_DELAY_MS = 5_000

function unique(values) {
  return [...new Set(values)].sort()
}

function relationshipFor(state, deviceId) {
  let relationship = state.relationships[deviceId]
  if (!relationship) {
    relationship = {
      friends: [],
      incomingInvites: [],
      outgoingInvites: [],
      blocked: [],
    }
    state.relationships[deviceId] = relationship
  }
  return relationship
}

export class RelationshipStore {
  #closed = false
  #directoryPromise
  #flushChain = Promise.resolve()
  #flushTimer
  #persistedRevision = 0
  #revision = 0

  constructor(filePath, {
    clock = Date.now,
    flushDelayMs = DEFAULT_FLUSH_DELAY_MS,
    onPersistenceError,
  } = {}) {
    this.filePath = filePath
    this.clock = clock
    this.flushDelayMs = flushDelayMs
    this.onPersistenceError = onPersistenceError
    this.lastPersistenceError = null
    this.state = this.#load()
  }

  #load() {
    if (!this.filePath) return EMPTY_STATE()
    try {
      const raw = fs.readFileSync(this.filePath, 'utf8')
      const value = JSON.parse(raw)
      if (!value || value.version !== 1 || typeof value.devices !== 'object' || typeof value.relationships !== 'object') {
        throw new Error('unsupported relationship store structure')
      }
      return value
    } catch (error) {
      if (error?.code === 'ENOENT') return EMPTY_STATE()
      throw new Error(`无法读取关系数据库: ${error.message}`)
    }
  }

  #markDirty() {
    this.#revision += 1
    this.#scheduleFlush(this.flushDelayMs)
  }

  #scheduleFlush(delay) {
    if (!this.filePath || this.#closed || this.#flushTimer) return
    this.#flushTimer = setTimeout(() => {
      this.#flushTimer = undefined
      void this.flush().catch((error) => {
        this.onPersistenceError?.(error)
      })
    }, delay)
    this.#flushTimer.unref?.()
  }

  #ensureDirectory() {
    if (!this.#directoryPromise) {
      this.#directoryPromise = fs.promises
        .mkdir(path.dirname(this.filePath), { recursive: true })
        .catch((error) => {
          this.#directoryPromise = undefined
          throw error
        })
    }
    return this.#directoryPromise
  }

  async #atomicWrite(payload) {
    const temporary = `${this.filePath}.${process.pid}.${crypto.randomUUID()}.tmp`
    await this.#ensureDirectory()
    let handle
    try {
      handle = await fs.promises.open(temporary, 'wx', 0o600)
      await handle.writeFile(payload, 'utf8')
      await handle.sync()
      await handle.close()
      handle = undefined
      await fs.promises.rename(temporary, this.filePath)
    } catch (error) {
      await handle?.close().catch(() => {})
      await fs.promises.unlink(temporary).catch(() => {})
      throw error
    }
  }

  async #flushThrough(targetRevision) {
    if (this.#persistedRevision >= targetRevision) return
    const snapshotRevision = this.#revision
    const payload = `${JSON.stringify(this.state)}\n`
    await this.#atomicWrite(payload)
    this.#persistedRevision = snapshotRevision
    this.lastPersistenceError = null
    if (snapshotRevision < targetRevision) {
      await this.#flushThrough(targetRevision)
    }
  }

  async flush({ scheduleRetry = true } = {}) {
    if (!this.filePath) return
    if (this.#flushTimer) {
      clearTimeout(this.#flushTimer)
      this.#flushTimer = undefined
    }

    const targetRevision = this.#revision
    const run = () => this.#flushThrough(targetRevision)
    const operation = this.#flushChain.then(run, run)
    this.#flushChain = operation.catch(() => {})
    try {
      await operation
    } catch (error) {
      this.lastPersistenceError = error
      if (scheduleRetry) this.#scheduleFlush(Math.max(RETRY_FLUSH_DELAY_MS, this.flushDelayMs))
      throw error
    }
  }

  async close() {
    if (this.#flushTimer) {
      clearTimeout(this.#flushTimer)
      this.#flushTimer = undefined
    }
    await this.flush({ scheduleRetry: false })
    this.#closed = true
  }

  registerDevice(deviceId, publicKey, nickname) {
    const publicKeyBytes = Buffer.from(publicKey, 'base64url')
    if (publicKeyBytes.length !== 32 || publicKeyBytes.toString('base64url') !== publicKey) {
      throw new Error('设备公钥格式无效')
    }
    const fingerprint = crypto.createHash('sha256').update(publicKeyBytes).digest('hex')
    if (fingerprint !== deviceId) {
      throw new Error('设备编号与公钥指纹不一致')
    }

    const existing = this.state.devices[deviceId]
    if (existing && existing.publicKey !== publicKey) {
      throw new Error('设备身份与已登记公钥不一致')
    }
    const now = this.clock()
    let changed = false
    if (!existing) {
      this.state.devices[deviceId] = {
        publicKey,
        nickname,
        createdAt: now,
        lastSeenAt: now,
      }
      changed = true
    } else {
      existing.lastSeenAt = now
      if (existing.nickname !== nickname) {
        existing.nickname = nickname
        changed = true
      }
    }
    relationshipFor(this.state, deviceId)
    if (changed) this.#markDirty()
    return this.state.devices[deviceId]
  }

  device(deviceId) {
    return this.state.devices[deviceId]
  }

  relationship(deviceId) {
    return relationshipFor(this.state, deviceId)
  }

  isBlocked(left, right) {
    return relationshipFor(this.state, left).blocked.includes(right)
      || relationshipFor(this.state, right).blocked.includes(left)
  }

  areFriends(left, right) {
    return left !== right
      && !this.isBlocked(left, right)
      && relationshipFor(this.state, left).friends.includes(right)
  }

  rememberFriends(left, right) {
    if (!left || !right || left === right || this.isBlocked(left, right)) return false
    const leftRelationship = relationshipFor(this.state, left)
    const rightRelationship = relationshipFor(this.state, right)
    let changed = false
    if (!leftRelationship.friends.includes(right)) {
      leftRelationship.friends = unique([...leftRelationship.friends, right])
      changed = true
    }
    if (!rightRelationship.friends.includes(left)) {
      rightRelationship.friends = unique([...rightRelationship.friends, left])
      changed = true
    }
    changed = this.#removeInvites(leftRelationship, right) || changed
    changed = this.#removeInvites(rightRelationship, left) || changed
    if (changed) this.#markDirty()
    return changed
  }

  requestFriend(from, to) {
    if (from === to) throw new Error('不能向自己发送好友邀请')
    if (!this.device(to)) throw new Error('目标设备未登记')
    if (this.isBlocked(from, to)) throw new Error('双方存在拉黑关系')
    if (this.areFriends(from, to)) return false
    const source = relationshipFor(this.state, from)
    const target = relationshipFor(this.state, to)
    if (!source.outgoingInvites.includes(to) || !target.incomingInvites.includes(from)) {
      source.outgoingInvites = unique([...source.outgoingInvites, to])
      target.incomingInvites = unique([...target.incomingInvites, from])
      this.#markDirty()
      return true
    }
    return false
  }

  acceptFriend(actor, requester) {
    if (this.isBlocked(actor, requester)) throw new Error('双方存在拉黑关系')
    const actorRelationship = relationshipFor(this.state, actor)
    const requesterRelationship = relationshipFor(this.state, requester)
    const hasInvite = actorRelationship.incomingInvites.includes(requester)
      && requesterRelationship.outgoingInvites.includes(actor)
    if (!hasInvite) throw new Error('好友邀请不存在')
    return this.rememberFriends(actor, requester)
  }

  removeFriend(left, right) {
    const leftRelationship = relationshipFor(this.state, left)
    const rightRelationship = relationshipFor(this.state, right)
    let changed = this.#removeFriendship(leftRelationship, rightRelationship, left, right)
    changed = this.#removeInvites(leftRelationship, right) || changed
    changed = this.#removeInvites(rightRelationship, left) || changed
    if (changed) this.#markDirty()
    return changed
  }

  block(actor, target) {
    if (actor === target) throw new Error('不能拉黑自己的设备')
    const actorRelationship = relationshipFor(this.state, actor)
    const targetRelationship = relationshipFor(this.state, target)
    let changed = false
    if (!actorRelationship.blocked.includes(target)) {
      actorRelationship.blocked = unique([...actorRelationship.blocked, target])
      changed = true
    }
    changed = this.#removeFriendship(actorRelationship, targetRelationship, target, actor) || changed
    changed = this.#removeInvites(actorRelationship, target) || changed
    changed = this.#removeInvites(targetRelationship, actor) || changed
    if (changed) this.#markDirty()
    return this.relationship(actor)
  }

  unblock(actor, target) {
    const actorRelationship = relationshipFor(this.state, actor)
    const next = actorRelationship.blocked.filter(value => value !== target)
    const changed = next.length !== actorRelationship.blocked.length
    actorRelationship.blocked = next
    if (changed) this.#markDirty()
    return actorRelationship
  }

  #removeFriendship(leftRelationship, rightRelationship, left, right) {
    const changed = leftRelationship.friends.includes(right)
      || rightRelationship.friends.includes(left)
    leftRelationship.friends = leftRelationship.friends.filter(value => value !== right)
    rightRelationship.friends = rightRelationship.friends.filter(value => value !== left)
    return changed
  }

  #removeInvites(relationship, other) {
    const changed = relationship.incomingInvites.includes(other)
      || relationship.outgoingInvites.includes(other)
    relationship.incomingInvites = relationship.incomingInvites.filter(value => value !== other)
    relationship.outgoingInvites = relationship.outgoingInvites.filter(value => value !== other)
    return changed
  }
}
