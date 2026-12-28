import crypto from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'

const EMPTY_STATE = () => ({
  version: 1,
  devices: {},
  relationships: {},
})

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
  constructor(filePath, { clock = Date.now } = {}) {
    this.filePath = filePath
    this.clock = clock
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
    }
    catch (error) {
      if (error?.code === 'ENOENT') return EMPTY_STATE()
      throw new Error(`无法读取关系数据库: ${error.message}`)
    }
  }

  #persist() {
    if (!this.filePath) return
    fs.mkdirSync(path.dirname(this.filePath), { recursive: true })
    const temporary = `${this.filePath}.${process.pid}.${crypto.randomUUID()}.tmp`
    const payload = `${JSON.stringify(this.state, null, 2)}\n`
    fs.writeFileSync(temporary, payload, { encoding: 'utf8', mode: 0o600 })
    fs.renameSync(temporary, this.filePath)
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
    if (!existing) {
      this.state.devices[deviceId] = {
        publicKey,
        nickname,
        createdAt: this.clock(),
        lastSeenAt: this.clock(),
      }
    }
    else {
      existing.nickname = nickname
      existing.lastSeenAt = this.clock()
    }
    relationshipFor(this.state, deviceId)
    this.#persist()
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
    const changed = !leftRelationship.friends.includes(right) || !rightRelationship.friends.includes(left)
    leftRelationship.friends = unique([...leftRelationship.friends, right])
    rightRelationship.friends = unique([...rightRelationship.friends, left])
    this.#removeInvites(leftRelationship, right)
    this.#removeInvites(rightRelationship, left)
    if (changed) this.#persist()
    return changed
  }

  requestFriend(from, to) {
    if (from === to) throw new Error('不能向自己发送好友邀请')
    if (!this.device(to)) throw new Error('目标设备未登记')
    if (this.isBlocked(from, to)) throw new Error('双方存在拉黑关系')
    if (this.areFriends(from, to)) return false
    const source = relationshipFor(this.state, from)
    const target = relationshipFor(this.state, to)
    if (!source.outgoingInvites.includes(to)) {
      source.outgoingInvites = unique([...source.outgoingInvites, to])
      target.incomingInvites = unique([...target.incomingInvites, from])
      this.#persist()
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
    const changed = leftRelationship.friends.includes(right) || rightRelationship.friends.includes(left)
    leftRelationship.friends = leftRelationship.friends.filter(value => value !== right)
    rightRelationship.friends = rightRelationship.friends.filter(value => value !== left)
    if (changed) this.#persist()
    return changed
  }

  block(actor, target) {
    if (actor === target) throw new Error('不能拉黑自己的设备')
    const actorRelationship = relationshipFor(this.state, actor)
    const targetRelationship = relationshipFor(this.state, target)
    actorRelationship.blocked = unique([...actorRelationship.blocked, target])
    this.#removeFriendship(actorRelationship, targetRelationship, target, actor)
    this.#removeInvites(actorRelationship, target)
    this.#removeInvites(targetRelationship, actor)
    this.#persist()
    return this.relationship(actor)
  }

  unblock(actor, target) {
    const actorRelationship = relationshipFor(this.state, actor)
    const next = actorRelationship.blocked.filter(value => value !== target)
    const changed = next.length !== actorRelationship.blocked.length
    actorRelationship.blocked = next
    if (changed) this.#persist()
    return actorRelationship
  }

  #removeFriendship(leftRelationship, rightRelationship, left, right) {
    leftRelationship.friends = leftRelationship.friends.filter(value => value !== right)
    rightRelationship.friends = rightRelationship.friends.filter(value => value !== left)
  }

  #removeInvites(relationship, other) {
    relationship.incomingInvites = relationship.incomingInvites.filter(value => value !== other)
    relationship.outgoingInvites = relationship.outgoingInvites.filter(value => value !== other)
  }
}
