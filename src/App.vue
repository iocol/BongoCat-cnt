<script setup lang="ts">
import type { UnlistenFn } from '@tauri-apps/api/event'

import { HappyProvider } from '@antdv-next/happy-work-theme'
import { invoke } from '@tauri-apps/api/core'
import { emit, listen } from '@tauri-apps/api/event'
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import { error as logError } from '@tauri-apps/plugin-log'
import { openUrl } from '@tauri-apps/plugin-opener'
import { useEventListener } from '@vueuse/core'
import { ConfigProvider, theme } from 'antdv-next'
import { isString } from 'es-toolkit'
import isURL from 'is-url'
import { nextTick, onMounted, onUnmounted, watch } from 'vue'
import { useI18n } from 'vue-i18n'

import type {
  BuddyRuntimeSettings,
  RuntimeSnapshot,
  SettingsSnapshot,
  StatsRuntimeSettings,
  WindowBounds,
} from '@/runtime/protocol'
import type { BuddyStatus } from '@/stores/buddy'

import { useWindowState } from '@/composables/useWindowState'
import { LANGUAGE, LISTEN_KEY } from '@/constants'
import { getAntdLocale } from '@/locales/index.ts'
import Preference from '@/pages/preference/index.vue'
import { acceptanceLog } from '@/runtime/acceptanceLog'
import { NATIVE_EVENT, RUNTIME_EVENT, RUNTIME_INVOKE } from '@/runtime/protocol'
import { useAppStore } from '@/stores/app'
import { useBuddyStore } from '@/stores/buddy'
import { useCatStore } from '@/stores/cat'
import { useGeneralStore } from '@/stores/general'
import { useModelStore } from '@/stores/model'
import { useShortcutStore } from '@/stores/shortcut.ts'
import { useStatsStore } from '@/stores/stats'

const appStore = useAppStore()
const modelStore = useModelStore()
const catStore = useCatStore()
const generalStore = useGeneralStore()
const shortcutStore = useShortcutStore()
const statsStore = useStatsStore()
const buddyStore = useBuddyStore()
const appWindow = getCurrentWebviewWindow()
const { isRestored, restoreState } = useWindowState()
const { darkAlgorithm, defaultAlgorithm } = theme
const { locale } = useI18n()

const unlisteners: UnlistenFn[] = []
let emitTimer: ReturnType<typeof setTimeout> | undefined
let syncing = true
let bridgeReady = false
let closing = false
let syncRevision = 0

function clonePlain<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T
}

function createSettingsSnapshot(): SettingsSnapshot {
  return clonePlain({
    cat: {
      model: catStore.model,
      window: catStore.window,
    },
    general: {
      app: generalStore.app,
      appearance: generalStore.appearance,
      update: generalStore.update,
    },
    model: {
      models: modelStore.models,
      currentModel: modelStore.currentModel,
      shortcuts: modelStore.shortcuts,
    },
    shortcut: {
      visibleCat: shortcutStore.visibleCat,
      visiblePreference: shortcutStore.visiblePreference,
      mirrorMode: shortcutStore.mirrorMode,
      penetrable: shortcutStore.penetrable,
      alwaysOnTop: shortcutStore.alwaysOnTop,
    },
    preferenceWindowState: appStore.windowState.preference ?? {},
  })
}

function emitSettingsChanged(): void {
  if (syncing || !bridgeReady || closing) return
  if (emitTimer) clearTimeout(emitTimer)

  emitTimer = setTimeout(() => {
    emitTimer = undefined
    void emit(RUNTIME_EVENT.SETTINGS_CHANGED, createSettingsSnapshot())
  }, 50)
}

function replaceRecord(target: Record<string, unknown>, source: Record<string, unknown>): void {
  for (const key of Object.keys(target)) delete target[key]
  Object.assign(target, clonePlain(source))
}

function copyStats(source: StatsRuntimeSettings): void {
  Object.assign(statsStore.display, clonePlain(source.display))
  statsStore.todayDate = source.todayDate
  statsStore.todayActiveSeconds = source.todayActiveSeconds
  statsStore.todayKeyPresses = source.todayKeyPresses
  statsStore.todayMouseClicks = source.todayMouseClicks
  statsStore.todayGamepadPresses = source.todayGamepadPresses
  statsStore.todayGamepadStickSeconds = source.todayGamepadStickSeconds
  statsStore.lastKeyPresses = source.lastKeyPresses
  statsStore.lastMouseClicks = source.lastMouseClicks
  statsStore.lastGamepadPresses = source.lastGamepadPresses
  replaceRecord(statsStore.dailyRecords, source.dailyRecords)
}

function applyBuddyRuntime(source: Pick<BuddyRuntimeSettings, 'connected' | 'clientId' | 'peers' | 'error'>): void {
  buddyStore.connected = source.connected
  buddyStore.clientId = source.clientId
  buddyStore.peers = clonePlain(source.peers)
  buddyStore.error = source.error
}

async function applyRuntimeSnapshot(snapshot: RuntimeSnapshot): Promise<void> {
  const revision = ++syncRevision
  syncing = true

  Object.assign(catStore.model, clonePlain(snapshot.cat.model))
  Object.assign(catStore.window, clonePlain(snapshot.cat.window))
  Object.assign(generalStore.app, clonePlain(snapshot.general.app))
  Object.assign(generalStore.appearance, clonePlain(snapshot.general.appearance))
  Object.assign(generalStore.update, clonePlain(snapshot.general.update))

  modelStore.models = clonePlain(snapshot.model.models)
  modelStore.currentModel = modelStore.models.find(model =>
    model.id === snapshot.model.currentModel?.id) ?? clonePlain(snapshot.model.currentModel)
  modelStore.currentMotions = clonePlain(snapshot.model.currentMotions)
  modelStore.currentExpressions = clonePlain(snapshot.model.currentExpressions)
  modelStore.modelReady = snapshot.model.modelReady
  replaceRecord(modelStore.shortcuts, snapshot.model.shortcuts)

  Object.assign(shortcutStore, clonePlain(snapshot.shortcut))
  copyStats(snapshot.stats)
  applyBuddyRuntime(snapshot.buddy)

  replaceRecord(appStore.windowState, snapshot.app.windowState)

  bridgeReady = true
  await nextTick()
  if (revision === syncRevision) syncing = false
}

async function applyStatsChanged(source: StatsRuntimeSettings): Promise<void> {
  const revision = ++syncRevision
  syncing = true
  copyStats(source)
  await nextTick()
  if (revision === syncRevision) syncing = false
}

async function applyBuddyChanged(source: BuddyRuntimeSettings): Promise<void> {
  const revision = ++syncRevision
  syncing = true
  applyBuddyRuntime(source)
  await nextTick()
  if (revision === syncRevision) syncing = false
}

async function flushSettings(): Promise<SettingsSnapshot> {
  if (emitTimer) {
    clearTimeout(emitTimer)
    emitTimer = undefined
  }

  const snapshot = createSettingsSnapshot()
  await emit(RUNTIME_EVENT.SETTINGS_CHANGED, snapshot)
  await Promise.all([
    generalStore.$tauri.saveNow(),
    modelStore.$tauri.saveNow(),
    shortcutStore.$tauri.saveNow(),
    buddyStore.saveDraft(),
  ])
  acceptanceLog('settings', 'flushed', { sections: Object.keys(snapshot) })
  return snapshot
}

async function closePreference(): Promise<void> {
  if (closing) return

  acceptanceLog('settings', 'close-requested')
  closing = true
  const snapshot = await flushSettings()
  await emit(RUNTIME_EVENT.SETTINGS_FLUSHED, { closing: true, snapshot })
  acceptanceLog('settings', 'destroying')
  await appWindow.destroy()
}

async function flushAndAcknowledge(): Promise<void> {
  await flushSettings()
  await emit(RUNTIME_EVENT.SETTINGS_FLUSHED, { closing: false })
}

watch(
  () => ({
    catModel: catStore.model,
    catWindow: catStore.window,
    generalApp: generalStore.app,
    generalAppearance: generalStore.appearance,
    generalUpdate: generalStore.update,
    models: modelStore.models,
    currentModel: modelStore.currentModel,
    shortcuts: modelStore.shortcuts,
    shortcut: {
      visibleCat: shortcutStore.visibleCat,
      visiblePreference: shortcutStore.visiblePreference,
      mirrorMode: shortcutStore.mirrorMode,
      penetrable: shortcutStore.penetrable,
      alwaysOnTop: shortcutStore.alwaysOnTop,
    },
    preferenceWindowState: appStore.windowState.preference,
  }),
  emitSettingsChanged,
  { deep: true },
)

watch(() => statsStore.resetRevision, () => {
  if (syncing || !bridgeReady) return
  void invoke<StatsRuntimeSettings>(RUNTIME_INVOKE.RESET_STATS)
    .then(copyStats)
    .catch(cause => logError(`[stats] reset failed: ${String(cause)}`))
})

watch(
  () => [statsStore.display.visible, statsStore.display.position] as const,
  ([visible, position]) => {
    if (syncing || !bridgeReady) return
    void invoke<StatsRuntimeSettings>(RUNTIME_INVOKE.SET_STATS_DISPLAY, {
      display: { visible, position },
    })
      .then(copyStats)
      .catch(cause => logError(`[stats] display update failed: ${String(cause)}`))
  },
)

watch(() => generalStore.appearance.language, (value) => {
  locale.value = value ?? LANGUAGE.EN_US
})

onMounted(async () => {
  try {
    acceptanceLog('settings', 'window-mounted')
    await generalStore.$tauri.start()
    await generalStore.init()
    await appStore.$tauri.start()
    await appStore.init()
    await modelStore.$tauri.start()
    await modelStore.init()
    await catStore.$tauri.start()
    catStore.init()
    await shortcutStore.$tauri.start()
    shortcutStore.init()
    buddyStore.init()
    await restoreState()

    unlisteners.push(
      await listen<RuntimeSnapshot>(RUNTIME_EVENT.RUNTIME_READY, ({ payload }) => {
        void applyRuntimeSnapshot(payload)
      }),
      await listen<RuntimeSnapshot>(RUNTIME_EVENT.SNAPSHOT, ({ payload }) => {
        void applyRuntimeSnapshot(payload)
      }),
      await listen<StatsRuntimeSettings>(RUNTIME_EVENT.STATS_CHANGED, ({ payload }) => {
        void applyStatsChanged(payload)
      }),
      await listen<BuddyRuntimeSettings>(RUNTIME_EVENT.BUDDY_CHANGED, ({ payload }) => {
        void applyBuddyChanged(payload)
      }),
      await listen<WindowBounds>(RUNTIME_EVENT.WINDOW_STATE_CHANGED, ({ payload }) => {
        appStore.windowState.main = clonePlain(payload)
      }),
      await listen<StatsRuntimeSettings>(NATIVE_EVENT.STATS_CHANGED, ({ payload }) => {
        void applyStatsChanged(payload)
      }),
      await listen<BuddyStatus>(NATIVE_EVENT.BUDDY_STATUS_CHANGED, ({ payload }) => {
        buddyStore.applyStatus(payload)
      }),
      await listen<BuddyStatus['peers']>(NATIVE_EVENT.BUDDY_PEERS_UPDATED, ({ payload }) => {
        buddyStore.peers = payload
      }),
      await listen<string>(NATIVE_EVENT.BUDDY_ERROR, ({ payload }) => {
        buddyStore.error = payload
      }),
      await listen(RUNTIME_EVENT.FLUSH_SETTINGS, () => {
        void flushAndAcknowledge()
      }),
      await listen(RUNTIME_EVENT.PREFERENCE_CLOSE_REQUESTED, () => {
        void closePreference()
      }),
      await listen(LISTEN_KEY.APP_EXITING, () => {
        void flushSettings()
      }),
    )

    copyStats(await invoke<StatsRuntimeSettings>(RUNTIME_INVOKE.GET_STATS))
    syncing = false
    await emit(RUNTIME_EVENT.SETTINGS_READY)
    acceptanceLog('settings', 'bridge-ready')
  } catch (cause) {
    syncing = false
    await logError(`[settings] initialization failed: ${String(cause)}`)
  }
})

onUnmounted(() => {
  if (emitTimer) clearTimeout(emitTimer)
  unlisteners.splice(0).forEach(unlisten => unlisten())
})

useEventListener('unhandledrejection', ({ reason }) => {
  const message = isString(reason) ? reason : JSON.stringify(reason)
  void logError(message)
})

useEventListener('click', (event) => {
  const link = (event.target as HTMLElement).closest('a')
  if (!link) return

  const { href, target } = link
  if (target === '_blank') return

  event.preventDefault()
  if (!isURL(href)) return

  void openUrl(href)
})
</script>

<template>
  <HappyProvider
    v-slot="{ wave }"
    enabled
  >
    <ConfigProvider
      :locale="getAntdLocale(generalStore.appearance.language)"
      :theme="{
        algorithm: generalStore.appearance.isDark ? darkAlgorithm : defaultAlgorithm,
      }"
      :wave="wave"
    >
      <Preference v-if="isRestored" />
    </ConfigProvider>
  </HappyProvider>
</template>
