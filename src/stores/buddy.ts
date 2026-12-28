import { invoke } from '@tauri-apps/api/core'
import { defineStore } from 'pinia'
import { ref } from 'vue'

import type { BuddyConfig } from '@/runtime/protocol'

import { RUNTIME_INVOKE } from '@/runtime/protocol'

export interface TodayStats {
  key_presses: number
  mouse_clicks: number
  active_sec: number
}

export interface PeerInfo {
  nickname: string
  client_id: string
  online: boolean
  today: TodayStats
  first_seen_at: number
  last_seen_at: number
}

export interface BuddyStatus {
  connected: boolean
  client_id: string | null
  nickname: string
  peers: PeerInfo[]
}

interface NativeBuddyConfig {
  server_url: string
  room_id: string
  room_secret: string
  nickname: string
}

export const useBuddyStore = defineStore('buddy', () => {
  const serverUrl = ref('')
  const roomId = ref('')
  const roomSecret = ref('')
  const nickname = ref('')

  const connected = ref(false)
  const clientId = ref<string | null>(null)
  const peers = ref<PeerInfo[]>([])
  const error = ref<string | null>(null)

  const applyStatus = (status: BuddyStatus) => {
    connected.value = status.connected
    clientId.value = status.client_id
    peers.value = status.peers
    if (status.connected) error.value = null
  }

  const getConfig = (): NativeBuddyConfig => ({
    server_url: serverUrl.value,
    room_id: roomId.value,
    room_secret: roomSecret.value,
    nickname: nickname.value,
  })

  const start = async () => {
    error.value = null
    await invoke(RUNTIME_INVOKE.START_BUDDY, {
      config: getConfig(),
    })
  }

  const stop = async () => {
    await invoke(RUNTIME_INVOKE.STOP_BUDDY)
    applyStatus({ connected: false, client_id: null, nickname: nickname.value, peers: [] })
    error.value = null
  }

  const saveDraft = async () => {
    await invoke(RUNTIME_INVOKE.SAVE_BUDDY_CONFIG, {
      config: getConfig(),
    })
  }

  const removePeer = async (peerClientId: string) => {
    await invoke(RUNTIME_INVOKE.REMOVE_BUDDY_PEER, { clientId: peerClientId })
  }

  const init = async () => {
    const [config, status] = await Promise.all([
      invoke<NativeBuddyConfig>(RUNTIME_INVOKE.GET_BUDDY_CONFIG),
      invoke<BuddyStatus>(RUNTIME_INVOKE.GET_BUDDY_STATUS),
    ])
    if (config.room_id) {
      const next: BuddyConfig = {
        serverUrl: config.server_url,
        roomId: config.room_id,
        roomSecret: config.room_secret,
        nickname: config.nickname,
      }
      serverUrl.value = next.serverUrl
      roomId.value = next.roomId
      roomSecret.value = next.roomSecret
      nickname.value = next.nickname
    }
    applyStatus(status)
    error.value = null
  }

  return {
    serverUrl,
    roomId,
    roomSecret,
    nickname,
    connected,
    clientId,
    peers,
    error,
    start,
    stop,
    saveDraft,
    removePeer,
    init,
    applyStatus,
  }
})
