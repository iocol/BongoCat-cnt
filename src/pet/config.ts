import { invoke } from '@tauri-apps/api/core'
import { resolveResource } from '@tauri-apps/api/path'
import { nanoid } from 'nanoid'
import { getLocale } from 'tauri-plugin-locale-api'

import type {
  BuddyConfig,
  BuddyRuntimeSettings,
  CatRuntimeSettings,
  DailyRecord,
  GeneralRuntimeSettings,
  Language,
  ModelDescriptor,
  ModelMode,
  ModelRuntimeSettings,
  PeerInfo,
  ShortcutRuntimeSettings,
  StatsRuntimeSettings,
  Theme,
} from '@/runtime/protocol'

import { readStore } from '@/runtime/persistence'
import { RUNTIME_INVOKE } from '@/runtime/protocol'
import { join } from '@/utils/path'

export interface PetSettings {
  cat: CatRuntimeSettings
  general: GeneralRuntimeSettings
  model: ModelRuntimeSettings
  shortcut: ShortcutRuntimeSettings
  stats: StatsRuntimeSettings
  buddy: BuddyRuntimeSettings
}

const LANGUAGES: readonly Language[] = ['zh-CN', 'zh-TW', 'en-US', 'pt-BR', 'vi-VN']
const THEMES: readonly Theme[] = ['auto', 'light', 'dark']
const MODEL_MODES: readonly ModelMode[] = ['standard', 'keyboard', 'gamepad']
const STATS_POSITIONS = ['top-left', 'top-right', 'bottom-left', 'bottom-right'] as const

type UnknownRecord = Record<string, unknown>

function asRecord(value: unknown): UnknownRecord {
  return value && typeof value === 'object' ? value as UnknownRecord : {}
}

function booleanOr(value: unknown, fallback: boolean): boolean {
  return typeof value === 'boolean' ? value : fallback
}

function finiteNumberOr(value: unknown, fallback: number): number {
  return typeof value === 'number' && Number.isFinite(value) ? value : fallback
}

function stringOr(value: unknown, fallback: string): string {
  return typeof value === 'string' ? value : fallback
}

function isLanguage(value: unknown): value is Language {
  return typeof value === 'string' && LANGUAGES.includes(value as Language)
}

function isTheme(value: unknown): value is Theme {
  return typeof value === 'string' && THEMES.includes(value as Theme)
}

function isModelMode(value: unknown): value is ModelMode {
  return typeof value === 'string' && MODEL_MODES.includes(value as ModelMode)
}

async function detectLanguage(): Promise<Language> {
  const locale = await getLocale<string>().catch(() => 'en-US')
  return isLanguage(locale) ? locale : 'en-US'
}

export function normalizeCatSettings(raw: unknown): CatRuntimeSettings {
  const source = asRecord(raw)
  const migrated = source.migrated === true
  const model = asRecord(source.model)
  const windowState = asRecord(source.window)

  if (!migrated) {
    return {
      model: {
        mirror: booleanOr(source.mirrorMode, false),
        mouseMirror: booleanOr(source.mouseMirror, false),
        motionSound: true,
        behavior: true,
        autoReleaseDelay: 3,
        maxFPS: 30,
        ignoreMouse: false,
      },
      window: {
        visible: true,
        passThrough: booleanOr(source.penetrable, false),
        alwaysOnTop: booleanOr(source.alwaysOnTop, true),
        scale: finiteNumberOr(source.scale, 100),
        opacity: finiteNumberOr(source.opacity, 100),
        radius: 0,
        hideOnHover: false,
        hideOnHoverDelay: 0,
        keepInScreen: true,
      },
    }
  }

  return {
    model: {
      mirror: booleanOr(model.mirror, false),
      mouseMirror: booleanOr(model.mouseMirror, false),
      motionSound: booleanOr(model.motionSound, true),
      behavior: booleanOr(model.behavior, true),
      autoReleaseDelay: finiteNumberOr(model.autoReleaseDelay, 3),
      maxFPS: finiteNumberOr(model.maxFPS, 30),
      ignoreMouse: booleanOr(model.ignoreMouse, false),
    },
    window: {
      visible: booleanOr(windowState.visible, true),
      passThrough: booleanOr(windowState.passThrough, false),
      alwaysOnTop: booleanOr(windowState.alwaysOnTop, false),
      scale: finiteNumberOr(windowState.scale, 100),
      opacity: finiteNumberOr(windowState.opacity, 100),
      radius: finiteNumberOr(windowState.radius, 0),
      hideOnHover: booleanOr(windowState.hideOnHover, false),
      hideOnHoverDelay: finiteNumberOr(windowState.hideOnHoverDelay, 0),
      keepInScreen: booleanOr(windowState.keepInScreen, true),
    },
  }
}

export async function normalizeGeneralSettings(raw: unknown): Promise<GeneralRuntimeSettings> {
  const source = asRecord(raw)
  const migrated = source.migrated === true
  const app = asRecord(source.app)
  const appearance = asRecord(source.appearance)
  const update = asRecord(source.update)
  const language = isLanguage(appearance.language)
    ? appearance.language
    : await detectLanguage()

  if (!migrated) {
    return {
      app: {
        autostart: booleanOr(source.autostart, false),
        taskbarVisible: booleanOr(source.taskbarVisibility, false),
        trayVisible: true,
      },
      appearance: {
        theme: isTheme(source.theme) ? source.theme : 'auto',
        isDark: booleanOr(source.isDark, false),
        language,
      },
      update: {
        autoCheck: booleanOr(source.autoCheckUpdate, false),
      },
    }
  }

  return {
    app: {
      autostart: booleanOr(app.autostart, false),
      taskbarVisible: booleanOr(app.taskbarVisible, false),
      trayVisible: booleanOr(app.trayVisible, true),
    },
    appearance: {
      theme: isTheme(appearance.theme) ? appearance.theme : 'auto',
      isDark: booleanOr(appearance.isDark, false),
      language,
    },
    update: {
      autoCheck: booleanOr(update.autoCheck, false),
    },
  }
}

export function normalizeShortcutSettings(raw: unknown): ShortcutRuntimeSettings {
  const source = asRecord(raw)

  return {
    visibleCat: stringOr(source.visibleCat, ''),
    visiblePreference: stringOr(source.visiblePreference, ''),
    mirrorMode: stringOr(source.mirrorMode, ''),
    penetrable: stringOr(source.penetrable, ''),
    alwaysOnTop: stringOr(source.alwaysOnTop, ''),
  }
}

function normalizeDailyRecord(raw: unknown): DailyRecord {
  const source = asRecord(raw)

  return {
    keyPresses: finiteNumberOr(source.keyPresses, 0),
    mouseClicks: finiteNumberOr(source.mouseClicks, 0),
    activeSeconds: finiteNumberOr(source.activeSeconds, 0),
    gamepadPresses: finiteNumberOr(source.gamepadPresses, 0),
    gamepadStickSeconds: finiteNumberOr(source.gamepadStickSeconds, 0),
  }
}

export function normalizeStatsSettings(raw: unknown): StatsRuntimeSettings {
  const source = asRecord(raw)
  const display = asRecord(source.display)
  const position = STATS_POSITIONS.includes(display.position as typeof STATS_POSITIONS[number])
    ? display.position as StatsRuntimeSettings['display']['position']
    : 'bottom-left'
  const dailyRecords = Object.fromEntries(
    Object.entries(asRecord(source.dailyRecords)).map(([date, record]) => [
      date,
      normalizeDailyRecord(record),
    ]),
  )

  return {
    display: {
      visible: booleanOr(display.visible, true),
      position,
    },
    todayDate: stringOr(source.todayDate, ''),
    todayActiveSeconds: finiteNumberOr(source.todayActiveSeconds, 0),
    todayKeyPresses: finiteNumberOr(source.todayKeyPresses, 0),
    todayMouseClicks: finiteNumberOr(source.todayMouseClicks, 0),
    todayGamepadPresses: finiteNumberOr(source.todayGamepadPresses, 0),
    todayGamepadStickSeconds: finiteNumberOr(source.todayGamepadStickSeconds, 0),
    lastKeyPresses: finiteNumberOr(source.lastKeyPresses, 0),
    lastMouseClicks: finiteNumberOr(source.lastMouseClicks, 0),
    lastGamepadPresses: finiteNumberOr(source.lastGamepadPresses, 0),
    dailyRecords,
  }
}

function normalizePeer(raw: unknown): PeerInfo | undefined {
  const source = asRecord(raw)
  const today = asRecord(source.today)
  const clientId = stringOr(source.client_id, '')
  if (!clientId) return undefined

  return {
    nickname: stringOr(source.nickname, 'anonymous'),
    client_id: clientId,
    online: booleanOr(source.online, false),
    today: {
      key_presses: finiteNumberOr(today.key_presses, 0),
      mouse_clicks: finiteNumberOr(today.mouse_clicks, 0),
      active_sec: finiteNumberOr(today.active_sec, 0),
    },
    first_seen_at: finiteNumberOr(source.first_seen_at, 0),
    last_seen_at: finiteNumberOr(source.last_seen_at, 0),
  }
}

export function normalizeBuddyConfig(raw: unknown): BuddyConfig {
  const source = asRecord(raw)

  return {
    serverUrl: stringOr(source.serverUrl, ''),
    roomId: stringOr(source.roomId, ''),
    roomSecret: stringOr(source.roomSecret, ''),
    nickname: stringOr(source.nickname, ''),
  }
}

export function normalizeBuddySettings(raw: unknown): BuddyRuntimeSettings {
  const source = asRecord(raw)
  const peers = Array.isArray(source.peers)
    ? source.peers.map(normalizePeer).filter((peer): peer is PeerInfo => Boolean(peer))
    : []

  return {
    ...normalizeBuddyConfig(raw),
    connected: false,
    clientId: null,
    peers,
    error: null,
  }
}

function normalizeModelDescriptor(raw: unknown): ModelDescriptor | undefined {
  const source = asRecord(raw)
  const id = stringOr(source.id, '')
  const path = stringOr(source.path, '')
  if (!id || !path || !isModelMode(source.mode)) return undefined

  return {
    id,
    path,
    mode: source.mode,
    isPreset: booleanOr(source.isPreset, false),
  }
}

export async function loadModelSettings(raw?: unknown): Promise<ModelRuntimeSettings> {
  const source = asRecord(raw)
  const storedModels = Array.isArray(source.models)
    ? source.models.map(normalizeModelDescriptor).filter((model): model is ModelDescriptor => Boolean(model))
    : []
  const modelsPath = await resolveResource('assets/models')
  const presets = MODEL_MODES.map((mode) => {
    const existing = storedModels.find(model => model.isPreset && model.mode === mode)

    return {
      id: existing?.id ?? nanoid(),
      path: join(modelsPath, mode),
      mode,
      isPreset: true,
    }
  })
  const models = [
    ...presets,
    ...storedModels.filter(model => !model.isPreset),
  ]
  const requestedId = stringOr(asRecord(source.currentModel).id, '')
  const currentModel = models.find(model => model.id === requestedId) ?? models[0]

  return {
    models,
    currentModel,
    shortcuts: asRecord(source.shortcuts) as Record<string, string>,
    currentMotions: [],
    currentExpressions: [],
    modelReady: false,
  }
}

export async function loadPetSettings(): Promise<PetSettings> {
  const [cat, general, model, shortcut, buddy] = await Promise.all([
    readStore('cat'),
    readStore('general'),
    readStore('model'),
    readStore('shortcut'),
    readStore('buddy'),
  ])
  const stats = await invoke<StatsRuntimeSettings>(RUNTIME_INVOKE.GET_STATS)

  return {
    cat: normalizeCatSettings(cat),
    general: await normalizeGeneralSettings(general),
    model: await loadModelSettings(model),
    shortcut: normalizeShortcutSettings(shortcut),
    stats,
    buddy: normalizeBuddySettings(buddy),
  }
}
