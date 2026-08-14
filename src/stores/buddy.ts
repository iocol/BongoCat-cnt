import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { defineStore } from 'pinia'
import { ref } from 'vue'

import { INVOKE_KEY, LISTEN_KEY } from '@/constants'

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

export const useBuddyStore = defineStore('buddy', () => {
  // Persisted config fields (auto-saved/restored by tauri-plugin-pinia)
  const serverUrl = ref('')
  const roomId = ref('')
  const roomSecret = ref('')
  const nickname = ref('')

  // Runtime state (not persisted)
  const connected = ref(false)
  const clientId = ref<string | null>(null)
  const peers = ref<PeerInfo[]>([])
  const error = ref<string | null>(null)

  // Status polling
  let pollTimer: ReturnType<typeof setInterval> | null = null
  let unlistenError: (() => void) | null = null
  let unlistenStatus: (() => void) | null = null

  const refresh = async () => {
    try {
      const status = await invoke<BuddyStatus>(INVOKE_KEY.GET_BUDDY_STATUS)
      connected.value = status.connected
      if (status.client_id) clientId.value = status.client_id
      const myId = clientId.value
      peers.value = myId ? status.peers.filter(p => p.client_id !== myId) : status.peers
    } catch {
      // ignore poll errors
    }
  }

  const startPolling = () => {
    stopPolling()
    refresh()
    pollTimer = setInterval(refresh, 5000)

    listen<string>(LISTEN_KEY.BUDDY_ERROR, ({ payload }) => {
      error.value = payload
    }).then((u) => {
      unlistenError = u
    })

    // Listen for server-assigned client ID (from welcome message)
    listen<string>('buddy:client-id', ({ payload }) => {
      clientId.value = payload
    })

    listen<BuddyStatus>(LISTEN_KEY.BUDDY_STATUS_CHANGED, ({ payload }) => {
      connected.value = payload.connected
      if (payload.client_id) clientId.value = payload.client_id
      const myId = clientId.value
      peers.value = myId ? payload.peers.filter(p => p.client_id !== myId) : payload.peers
    }).then((u) => {
      unlistenStatus = u
    })
  }

  const stopPolling = () => {
    if (pollTimer) {
      clearInterval(pollTimer)
      pollTimer = null
    }
    unlistenError?.()
    unlistenError = null
    unlistenStatus?.()
    unlistenStatus = null
  }

  // Actions
  const start = async () => {
    error.value = null
    await invoke(INVOKE_KEY.START_BUDDY, {
      config: {
        server_url: serverUrl.value,
        room_id: roomId.value,
        room_secret: roomSecret.value,
        nickname: nickname.value,
      },
    })
    startPolling()
  }

  const stop = async () => {
    stopPolling()
    await invoke(INVOKE_KEY.STOP_BUDDY)
    connected.value = false
    clientId.value = null
  }

  const pushStats = async (stats: TodayStats) => {
    if (!connected.value) return
    try {
      await invoke(INVOKE_KEY.PUSH_STATS, { stats })
    } catch {
      // peer push failures are non-fatal
    }
  }

  const removePeer = async (peerClientId: string) => {
    try {
      await invoke(INVOKE_KEY.REMOVE_BUDDY_PEER, { clientId: peerClientId })
      peers.value = peers.value.filter(p => p.client_id !== peerClientId)
    } catch {
      // ignore
    }
  }

  const getStatus = async (): Promise<BuddyStatus> => {
    return invoke<BuddyStatus>(INVOKE_KEY.GET_BUDDY_STATUS)
  }

  // Reset runtime state on init (config fields are auto-restored by plugin)
  const init = () => {
    connected.value = false
    clientId.value = null
    peers.value = []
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
    pushStats,
    removePeer,
    getStatus,
    startPolling,
    stopPolling,
    init,
  }
})
