import type { ExpressionInfo, MotionInfo } from 'easy-live2d'

export type Language = 'zh-CN' | 'zh-TW' | 'en-US' | 'pt-BR' | 'vi-VN'
export type Theme = 'auto' | 'light' | 'dark'
export type ModelMode = 'standard' | 'keyboard' | 'gamepad'

export interface CatRuntimeSettings {
  model: {
    mirror: boolean
    mouseMirror: boolean
    motionSound: boolean
    behavior: boolean
    autoReleaseDelay: number
    maxFPS: number
    ignoreMouse: boolean
  }
  window: {
    visible: boolean
    passThrough: boolean
    alwaysOnTop: boolean
    scale: number
    opacity: number
    radius: number
    hideOnHover: boolean
    hideOnHoverDelay: number
    keepInScreen: boolean
  }
}

export interface GeneralRuntimeSettings {
  app: {
    autostart: boolean
    taskbarVisible: boolean
    trayVisible: boolean
  }
  appearance: {
    theme: Theme
    isDark: boolean
    language: Language
  }
  update: {
    autoCheck: boolean
  }
}

export interface ModelDescriptor {
  id: string
  path: string
  mode: ModelMode
  isPreset: boolean
}

export interface ModelRuntimeSettings {
  models: ModelDescriptor[]
  currentModel?: ModelDescriptor
  shortcuts: Record<string, string>
  currentMotions: Array<[string, MotionInfo[]]>
  currentExpressions: ExpressionInfo[]
  modelReady: boolean
}

export interface ShortcutRuntimeSettings {
  visibleCat: string
  visiblePreference: string
  mirrorMode: string
  penetrable: string
  alwaysOnTop: string
}

export interface DailyRecord {
  keyPresses: number
  mouseClicks: number
  activeSeconds: number
  gamepadPresses: number
  gamepadStickSeconds: number
}

export interface StatsRuntimeSettings {
  display: {
    visible: boolean
    position: 'top-left' | 'top-right' | 'bottom-left' | 'bottom-right'
  }
  todayDate: string
  todayActiveSeconds: number
  todayKeyPresses: number
  todayMouseClicks: number
  todayGamepadPresses: number
  todayGamepadStickSeconds: number
  lastKeyPresses: number
  lastMouseClicks: number
  lastGamepadPresses: number
  dailyRecords: Record<string, DailyRecord>
}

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

export interface BuddyConfig {
  serverUrl: string
  roomId: string
  roomSecret: string
  nickname: string
}

export interface BuddyRuntimeSettings extends BuddyConfig {
  connected: boolean
  clientId: string | null
  peers: PeerInfo[]
  error: string | null
}

export interface WindowBounds {
  x?: number
  y?: number
  width?: number
  height?: number
}

export interface AppRuntimeSettings {
  windowState: Record<string, WindowBounds | undefined>
}

export interface RuntimeSnapshot {
  cat: CatRuntimeSettings
  general: GeneralRuntimeSettings
  model: ModelRuntimeSettings
  shortcut: ShortcutRuntimeSettings
  stats: StatsRuntimeSettings
  buddy: BuddyRuntimeSettings
  app: AppRuntimeSettings
}

export interface SettingsSnapshot {
  cat?: CatRuntimeSettings
  general?: GeneralRuntimeSettings
  model?: Pick<ModelRuntimeSettings, 'models' | 'currentModel' | 'shortcuts'>
  shortcut?: ShortcutRuntimeSettings
  buddyConfig?: BuddyConfig
  preferenceWindowState?: WindowBounds
}

export interface RenderWindowState {
  visible: boolean
  minimized: boolean
  occluded: boolean
  locked: boolean
  renderable: boolean
  webviewSuspended?: boolean
}

export type RuntimeCommand
  = | { type: 'reset-stats' }
    | { type: 'buddy-start', config: BuddyConfig }
    | { type: 'buddy-stop' }
    | { type: 'buddy-remove-peer', clientId: string }

export const RUNTIME_EVENT = {
  RUNTIME_READY: 'runtime:ready',
  SETTINGS_READY: 'runtime:settings-ready',
  SNAPSHOT: 'runtime:snapshot',
  SETTINGS_CHANGED: 'runtime:settings-changed',
  STATS_CHANGED: 'runtime:stats-changed',
  BUDDY_CHANGED: 'runtime:buddy-changed',
  WINDOW_STATE_CHANGED: 'runtime:window-state-changed',
  COMMAND: 'runtime:command',
  FLUSH_SETTINGS: 'runtime:flush-settings',
  SETTINGS_FLUSHED: 'runtime:settings-flushed',
  RENDER_WINDOW_STATE: 'render-window-state',
  PREFERENCE_CLOSE_REQUESTED: 'preference:close-requested',
} as const

export const RUNTIME_INVOKE = {
  CONFIGURE_INPUT: 'configure_input_runtime',
  START_RENDER_MONITOR: 'start_render_monitor',
  OPEN_PREFERENCE: 'plugin:custom-window|open_preference_window',
  TOGGLE_PREFERENCE: 'plugin:custom-window|toggle_preference_window',
  GET_STATS: 'get_stats',
  RESET_STATS: 'reset_stats',
  SET_STATS_DISPLAY: 'set_stats_display',
  FLUSH_STATS: 'flush_stats',
  GET_BUDDY_CONFIG: 'get_buddy_config',
  GET_BUDDY_STATUS: 'get_buddy_status',
  START_BUDDY: 'start_buddy',
  STOP_BUDDY: 'stop_buddy',
  SAVE_BUDDY_CONFIG: 'save_buddy_config',
  REMOVE_BUDDY_PEER: 'remove_buddy_peer',
  TAKE_BUDDY_REACTIONS: 'take_buddy_reactions',
} as const

export const NATIVE_EVENT = {
  STATS_CHANGED: 'stats:changed',
  BUDDY_STATUS_CHANGED: 'buddy:status-changed',
  BUDDY_PEERS_UPDATED: 'buddy:peers-updated',
  BUDDY_ERROR: 'buddy:error',
  BUDDY_REACTION: 'buddy:reaction',
} as const
