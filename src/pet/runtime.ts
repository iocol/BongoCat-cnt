import type { UnlistenFn } from '@tauri-apps/api/event'
import type { TrayIconOptions } from '@tauri-apps/api/tray'
import type { MotionInfo } from 'easy-live2d'

import { getName, getVersion } from '@tauri-apps/api/app'
import { invoke } from '@tauri-apps/api/core'
import { PhysicalPosition, PhysicalSize } from '@tauri-apps/api/dpi'
import { emit, listen } from '@tauri-apps/api/event'
import {
  CheckMenuItem,
  Menu,
  MenuItem,
  PredefinedMenuItem,
  Submenu,
} from '@tauri-apps/api/menu'
import { resolveResource, sep } from '@tauri-apps/api/path'
import { TrayIcon } from '@tauri-apps/api/tray'
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import { availableMonitors } from '@tauri-apps/api/window'
import { isRegistered, register, unregister } from '@tauri-apps/plugin-global-shortcut'
import { error as logError } from '@tauri-apps/plugin-log'
import { openUrl } from '@tauri-apps/plugin-opener'
import { exit, relaunch } from '@tauri-apps/plugin-process'
import { check as checkForUpdate } from '@tauri-apps/plugin-updater'

import type {
  AppRuntimeSettings,
  BuddyRuntimeSettings,
  CatRuntimeSettings,
  GeneralRuntimeSettings,
  ModelDescriptor,
  ModelRuntimeSettings,
  PeerInfo,
  RenderWindowState,
  RuntimeSnapshot,
  SettingsSnapshot,
  ShortcutRuntimeSettings,
  StatsRuntimeSettings,
  WindowBounds,
} from '@/runtime/protocol'

import { GITHUB_LINK, INVOKE_KEY, LISTEN_KEY, UPGRADE_LINK_ACCESS_KEY, WINDOW_LABEL } from '@/constants'
import { hideWindow, setAlwaysOnTop, setTaskbarVisibility, showWindow } from '@/plugins/window'
import { acceptanceLog } from '@/runtime/acceptanceLog'
import { readStore, writeStore } from '@/runtime/persistence'
import {
  NATIVE_EVENT,
  RUNTIME_EVENT,
  RUNTIME_INVOKE,
} from '@/runtime/protocol'
import { getCursorMonitor } from '@/utils/monitor'
import { isMac, isWindows } from '@/utils/platform'

import type { PetSettings } from './config'
import type { CursorPoint } from './renderer'
import type { PetUi } from './ui'

import { translate } from './i18n'
import { ensureModelShortcuts } from './modelShortcuts'
import { PetRenderer } from './renderer'

interface DeviceEvent {
  kind: 'KeyboardPress' | 'KeyboardRelease' | 'MousePress' | 'MouseRelease' | 'MouseMove'
  value: string | CursorPoint
}

interface GamepadEvent {
  kind: 'ButtonChanged' | 'AxisChanged'
  name: string
  value: number
}

interface BuddyStatus {
  connected: boolean
  client_id: string | null
  nickname: string
  peers: PeerInfo[]
}

interface BuddyReaction {
  from_client_id: string
  from_nickname: string
  emoji: string
  received_at: number
}

interface StickState {
  x: number
  y: number
  moved: boolean
  pressed: boolean
}

interface RegisteredShortcut {
  shortcut: string
  callback: () => void | Promise<void>
}

type ShortcutAction = keyof ShortcutRuntimeSettings
type UnknownRecord = Record<string, unknown>

const TRAY_ID = 'BONGO_CAT_TRAY'
const UPDATE_CHECK_INTERVAL = 24 * 60 * 60 * 1_000
const IDLE_THRESHOLD = 60_000
const IDLE_FPS_CAP = 5
const GAMEPAD_STICK_NAMES = new Set(['LeftStickX', 'LeftStickY', 'RightStickX', 'RightStickY'])
const GAMEPAD_THUMB_NAMES = new Set(['LeftThumb', 'RightThumb'])
const STICK_PARAMETERS: Record<string, string> = {
  LeftStickX: 'CatParamStickLX',
  LeftStickY: 'CatParamStickLY',
  RightStickX: 'CatParamStickRX',
  RightStickY: 'CatParamStickRY',
}

function asRecord(value: unknown): UnknownRecord {
  return value && typeof value === 'object' ? value as UnknownRecord : {}
}

function finiteNumber(value: unknown): number | undefined {
  return typeof value === 'number' && Number.isFinite(value) ? value : undefined
}

function normalizeWindowState(raw: unknown): Record<string, WindowBounds | undefined> {
  const result: Record<string, WindowBounds | undefined> = {}

  for (const [label, value] of Object.entries(asRecord(raw))) {
    const source = asRecord(value)
    const bounds: WindowBounds = {}
    const x = finiteNumber(source.x)
    const y = finiteNumber(source.y)
    const width = finiteNumber(source.width)
    const height = finiteNumber(source.height)

    if (x !== undefined) bounds.x = x
    if (y !== undefined) bounds.y = y
    if (width !== undefined) bounds.width = width
    if (height !== undefined) bounds.height = height

    result[label] = bounds
  }

  return result
}

function isInRange(value: number, minimum: number, maximum: number): boolean {
  return value >= minimum && value <= maximum
}

export class PetRuntime {
  private readonly appWindow = getCurrentWebviewWindow()
  private readonly unlisteners: UnlistenFn[] = []
  private readonly pressedKeys = new Set<string>()
  private readonly pressedMouseButtons = new Set<string>()
  private readonly pressedGamepadButtons = new Set<string>()
  private readonly stickStates: Record<string, number> = {}
  private readonly sticks: Record<'left' | 'right', StickState> = {
    left: { x: 0, y: 0, moved: false, pressed: false },
    right: { x: 0, y: 0, moved: false, pressed: false },
  }

  private readonly registeredShortcuts = new Map<string, RegisteredShortcut>()

  private cat: CatRuntimeSettings
  private general: GeneralRuntimeSettings
  private model: ModelRuntimeSettings
  private shortcut: ShortcutRuntimeSettings
  private stats: StatsRuntimeSettings
  private buddy: BuddyRuntimeSettings
  private app: AppRuntimeSettings = { windowState: {} }
  private appStoreState: UnknownRecord = {}
  private renderer?: PetRenderer
  private tray?: TrayIcon
  private trayRefreshTimer?: ReturnType<typeof setTimeout>
  private catSaveTimer?: ReturnType<typeof setTimeout>
  private appSaveTimer?: ReturnType<typeof setTimeout>
  private updateCheckTimer?: ReturnType<typeof setInterval>
  private idleTimer?: ReturnType<typeof setInterval>
  private hideOnHoverTimer?: ReturnType<typeof setTimeout>
  private wasCursorInWindow = false
  private lastInputTime = Date.now()
  private idleMode = false
  private catApplied = false
  private settingsReady = false
  private settingsFlushResolver?: () => void
  private shortcutSync = Promise.resolve()
  private pendingUpdateCheck = false
  private updateCheckRunning = false
  private lastRenderActive?: boolean
  private mouseMoveLogCount = 0
  private mouseMoveLogStartedAt = Date.now()
  private gamepadAxisLogCount = 0
  private gamepadAxisLogStartedAt = Date.now()
  private gamepadAxisLogLastValue?: number
  private windowPresented = true
  private pageSuspended = false
  private nativeRenderState: RenderWindowState = {
    visible: true,
    minimized: false,
    occluded: false,
    locked: false,
    renderable: true,
  }

  constructor(
    private readonly ui: PetUi,
    settings: PetSettings,
  ) {
    this.cat = settings.cat
    this.general = settings.general
    this.model = settings.model
    this.shortcut = settings.shortcut
    this.stats = settings.stats
    this.buddy = settings.buddy
  }

  async start(): Promise<void> {
    await this.loadAppState()
    await this.registerBridgeListeners()
    await this.registerVisibilityListeners()
    await this.registerModelControlListeners()
    await this.restoreMainWindowState()

    this.renderer = new PetRenderer(this.ui, this.cat, {
      onCursorMove: point => this.handleCursorForHover(point),
      onLoadingChanged: loading => this.ui.setLoading(loading),
      onModelLoaded: (model, motions, expressions) => this.handleModelLoaded(model, motions, expressions),
      onModelReady: (ready) => {
        this.model.modelReady = ready
        if (ready) this.broadcastSnapshot()
      },
      onScaleChanged: (scale) => {
        this.cat.window.scale = scale
        this.scheduleSaveCat()
        this.broadcastSnapshot()
      },
    })
    this.ui.surface.addEventListener('contextmenu', (event) => {
      void this.handleContextMenu(event)
    })

    this.applyCatSettings(this.cat, false, false)
    await this.applyGeneralSettings(this.general)
    await this.startInputRuntime()
    await this.startBuddyRuntime()
    await this.updateGlobalShortcuts(this.shortcut)
    this.startTimers()
    this.scheduleSaveCat()

    void this.renderer.loadModel(this.model)
    this.refreshRuntimeViews()
    acceptanceLog('runtime', 'start', {
      modelId: this.model.currentModel?.id,
      maxFPS: this.cat.model.maxFPS,
      autoReleaseDelay: this.cat.model.autoReleaseDelay,
      visible: this.cat.window.visible,
      passThrough: this.cat.window.passThrough,
      alwaysOnTop: this.cat.window.alwaysOnTop,
      behavior: this.cat.model.behavior,
    })
    void emit(RUNTIME_EVENT.RUNTIME_READY, this.createSnapshot())
  }

  async dispose(): Promise<void> {
    acceptanceLog('runtime', 'dispose')
    await this.persistRuntimeState()
    this.unlisteners.splice(0).forEach(unlisten => unlisten())
    this.renderer?.destroy()
    this.clearTimers()
    await this.clearShortcuts()
  }

  private async loadAppState(): Promise<void> {
    const stored = await readStore<UnknownRecord>('app')
    this.appStoreState = stored ?? {}
    this.app = {
      windowState: normalizeWindowState(this.appStoreState.windowState),
    }
  }

  private async registerBridgeListeners(): Promise<void> {
    this.unlisteners.push(
      await listen(RUNTIME_EVENT.SETTINGS_READY, () => {
        this.settingsReady = true
        acceptanceLog('settings', 'ready')
        this.broadcastSnapshot()
        if (this.pendingUpdateCheck) {
          this.pendingUpdateCheck = false
          void emit(LISTEN_KEY.UPDATE_APP)
        }
      }),
      await listen<SettingsSnapshot>(RUNTIME_EVENT.SETTINGS_CHANGED, ({ payload }) => {
        this.applySettingsSnapshot(payload)
      }),
      await listen<StatsRuntimeSettings>(NATIVE_EVENT.STATS_CHANGED, ({ payload }) => {
        this.stats = payload
        this.refreshRuntimeViews()
      }),
      await listen<{ closing?: boolean, snapshot?: SettingsSnapshot }>(RUNTIME_EVENT.SETTINGS_FLUSHED, ({ payload }) => {
        if (payload?.snapshot) this.applySettingsSnapshot(payload.snapshot)
        this.settingsFlushResolver?.()
        this.settingsFlushResolver = undefined
        if (payload?.closing) {
          this.settingsReady = false
          acceptanceLog('settings', 'flushed-and-closing')
        }
      }),
      await listen(LISTEN_KEY.APP_EXITING, () => {
        void this.persistRuntimeState()
      }),
    )
  }

  private async registerModelControlListeners(): Promise<void> {
    this.unlisteners.push(
      await listen<MotionInfo>(LISTEN_KEY.START_MOTION, ({ payload }) => {
        this.renderer?.startMotion(payload)
      }),
      await listen<number>(LISTEN_KEY.SET_EXPRESSION, ({ payload }) => {
        this.renderer?.setExpression(payload)
      }),
    )
  }

  private async registerVisibilityListeners(): Promise<void> {
    const handleVisibility = () => {
      acceptanceLog('render', 'page-visibility', { state: document.visibilityState })
      this.updateRenderActive()
    }
    const handlePageHide = () => {
      this.pageSuspended = true
      acceptanceLog('render', 'page-hide')
      this.updateRenderActive()
    }
    const handlePageShow = () => {
      this.pageSuspended = false
      acceptanceLog('render', 'page-show')
      this.updateRenderActive()
    }

    document.addEventListener('visibilitychange', handleVisibility)
    window.addEventListener('pagehide', handlePageHide)
    window.addEventListener('pageshow', handlePageShow)

    this.unlisteners.push(
      await listen<RenderWindowState>(RUNTIME_EVENT.RENDER_WINDOW_STATE, ({ payload }) => {
        const visibilityChanged = this.nativeRenderState.visible !== payload.visible
        this.nativeRenderState = payload
        this.windowPresented = payload.visible
        acceptanceLog('render', 'native-state', payload)
        this.updateRenderActive()
        if (visibilityChanged) this.scheduleTrayRefresh()
      }),
    )

    await invoke(RUNTIME_INVOKE.START_RENDER_MONITOR).catch(cause =>
      logError(`[pet-runtime] render monitor failed: ${String(cause)}`))
  }

  private async restoreMainWindowState(): Promise<void> {
    const bounds = this.app.windowState[WINDOW_LABEL.MAIN]

    if (bounds && finiteNumber(bounds.x) !== undefined && finiteNumber(bounds.y) !== undefined) {
      const monitors = await availableMonitors()
      const monitor = monitors.find(({ position, size }) =>
        bounds.x! >= position.x
        && bounds.x! <= position.x + size.width
        && bounds.y! >= position.y
        && bounds.y! <= position.y + size.height)

      if (monitor) {
        await this.appWindow.setPosition(new PhysicalPosition(bounds.x!, bounds.y!))
      }
    }

    if (bounds && finiteNumber(bounds.width) !== undefined && finiteNumber(bounds.height) !== undefined) {
      await this.appWindow.setSize(new PhysicalSize(bounds.width!, bounds.height!))
    }

    this.unlisteners.push(
      await this.appWindow.onMoved(({ payload }) => {
        const bounds = this.app.windowState[WINDOW_LABEL.MAIN] ?? {}
        this.app.windowState[WINDOW_LABEL.MAIN] = bounds
        Object.assign(bounds, {
          x: payload.x,
          y: payload.y,
        })
        this.emitMainWindowState()
        this.scheduleSaveApp()
        void this.clampMainWindowToMonitor()
      }),
      await this.appWindow.onResized(({ payload }) => {
        const bounds = this.app.windowState[WINDOW_LABEL.MAIN] ?? {}
        this.app.windowState[WINDOW_LABEL.MAIN] = bounds
        Object.assign(bounds, {
          width: payload.width,
          height: payload.height,
        })
        this.emitMainWindowState()
        this.scheduleSaveApp()
      }),
      await this.appWindow.onScaleChanged(() => {
        void this.clampMainWindowToMonitor()
      }),
    )
  }

  private async clampMainWindowToMonitor(): Promise<void> {
    if (!this.cat.window.keepInScreen) return

    const monitor = await getCursorMonitor()
    if (!monitor) return

    const [windowSize, windowPosition] = await Promise.all([
      this.appWindow.outerSize(),
      this.appWindow.outerPosition(),
    ])
    const { position, size } = monitor
    const clampedX = Math.max(position.x, Math.min(windowPosition.x, position.x + size.width - windowSize.width))
    const clampedY = Math.max(position.y, Math.min(windowPosition.y, position.y + size.height - windowSize.height))

    if (clampedX === windowPosition.x && clampedY === windowPosition.y) return

    await this.appWindow.setPosition(new PhysicalPosition(clampedX, clampedY))
  }

  private applyCatSettings(
    cat: CatRuntimeSettings,
    persist: boolean,
    broadcast: boolean,
  ): void {
    const previousVisible = this.cat.window.visible
    const visibilityChanged = !this.catApplied || previousVisible !== cat.window.visible
    const behaviorShortcutsChanged = this.cat.model.behavior !== cat.model.behavior
    this.cat = cat
    this.catApplied = true
    this.ui.applyCatWindow(cat)
    this.renderer?.applyCat(cat)
    this.updateMaxFPS()
    this.configureInputRuntime()
    if (behaviorShortcutsChanged) void this.updateModelShortcuts()

    setAlwaysOnTop(cat.window.alwaysOnTop)

    if (!cat.window.hideOnHover) {
      document.body.style.opacity = 'unset'
      void this.appWindow.setIgnoreCursorEvents(cat.window.passThrough)
    } else {
      void this.appWindow.setIgnoreCursorEvents(cat.window.passThrough)
    }

    if (visibilityChanged) {
      this.setWindowPresented(cat.window.visible)
    } else if (this.windowPresented) {
      this.nativeRenderState = {
        ...this.nativeRenderState,
        visible: true,
        renderable: !this.nativeRenderState.minimized
          && !this.nativeRenderState.occluded
          && !this.nativeRenderState.locked,
      }
    }

    this.updateHands()
    this.updateRenderActive()
    if (persist) this.scheduleSaveCat()
    if (broadcast) this.broadcastSnapshot()
    this.scheduleTrayRefresh()
  }

  private async applyGeneralSettings(general: GeneralRuntimeSettings): Promise<void> {
    this.general = general
    this.ui.setLanguage(general.appearance.language)
    setTaskbarVisibility(general.app.taskbarVisible)
    await this.applyTrayVisibility(general.app.trayVisible)
    this.scheduleTrayRefresh()
    this.syncUpdateCheckTimer()
  }

  private applySettingsSnapshot(snapshot: SettingsSnapshot): void {
    acceptanceLog('settings', 'snapshot-applied', {
      sections: Object.keys(snapshot),
      cat: snapshot.cat && {
        maxFPS: snapshot.cat.model.maxFPS,
        behavior: snapshot.cat.model.behavior,
        visible: snapshot.cat.window.visible,
        passThrough: snapshot.cat.window.passThrough,
        alwaysOnTop: snapshot.cat.window.alwaysOnTop,
      },
      modelId: snapshot.model?.currentModel?.id,
    })

    if (snapshot.cat) {
      this.applyCatSettings(snapshot.cat, true, false)
    }

    if (snapshot.general) {
      void this.applyGeneralSettings(snapshot.general)
    }

    if (snapshot.shortcut) {
      this.shortcut = snapshot.shortcut
      void this.updateGlobalShortcuts(this.shortcut)
    }

    if (snapshot.preferenceWindowState) {
      this.app.windowState[WINDOW_LABEL.PREFERENCE] = snapshot.preferenceWindowState
      this.scheduleSaveApp()
    }

    if (snapshot.model) {
      const previousModelId = this.model.currentModel?.id
      const previousModelPath = this.model.currentModel?.path
      const nextModelId = snapshot.model.currentModel?.id
      const nextModelPath = snapshot.model.currentModel?.path

      this.model = {
        ...this.model,
        models: snapshot.model.models,
        currentModel: snapshot.model.currentModel,
        shortcuts: snapshot.model.shortcuts,
      }

      if (previousModelId !== nextModelId || previousModelPath !== nextModelPath) {
        acceptanceLog('model', 'change', { from: previousModelId, to: nextModelId })
        this.model.currentMotions = []
        this.model.currentExpressions = []
        this.model.modelReady = false
        void this.updateModelShortcuts()
      } else {
        void this.updateModelShortcuts()
      }

      if (previousModelId !== nextModelId || previousModelPath !== nextModelPath) {
        void this.renderer?.loadModel(this.model)
      }
    }
  }

  private handleModelLoaded(
    model: ModelDescriptor,
    motions: ModelRuntimeSettings['currentMotions'],
    expressions: ModelRuntimeSettings['currentExpressions'],
  ): void {
    this.model.currentMotions = motions
    this.model.currentExpressions = expressions
    acceptanceLog('model', 'loaded', {
      id: model.id,
      motionGroups: motions.length,
      expressionCount: expressions.length,
    })

    if (ensureModelShortcuts(this.model.shortcuts, model.id, motions, expressions)) {
      void this.persistModel()
      this.broadcastSnapshot()
    }

    void this.updateModelShortcuts()
  }

  private async startInputRuntime(): Promise<void> {
    await this.configureInputRuntime()
    void invoke(INVOKE_KEY.START_DEVICE_LISTENING).catch(cause =>
      logError(`[pet-runtime] device listener failed: ${String(cause)}`))
    void invoke(INVOKE_KEY.START_GAMEPAD_LISTING).catch(cause =>
      logError(`[pet-runtime] gamepad listener failed: ${String(cause)}`))

    this.unlisteners.push(
      await listen<DeviceEvent>(LISTEN_KEY.DEVICE_CHANGED, ({ payload }) => {
        this.handleDeviceEvent(payload)
      }),
      await listen<GamepadEvent>(LISTEN_KEY.GAMEPAD_CHANGED, ({ payload }) => {
        this.handleGamepadEvent(payload)
      }),
    )
  }

  private async configureInputRuntime(): Promise<void> {
    const maxFPS = this.cat.model.maxFPS > 0 ? this.cat.model.maxFPS : 60
    const autoReleaseDelay = isWindows
      ? Math.max(1, Math.round(this.cat.model.autoReleaseDelay * 1000))
      : 0

    await invoke(RUNTIME_INVOKE.CONFIGURE_INPUT, {
      maxFps: Math.max(1, Math.min(250, maxFPS)),
      autoReleaseDelayMs: autoReleaseDelay,
    }).catch(() => {})
  }

  private logMouseMove(): void {
    const now = Date.now()
    if (this.mouseMoveLogCount === 0) this.mouseMoveLogStartedAt = now
    this.mouseMoveLogCount++

    const elapsed = now - this.mouseMoveLogStartedAt
    if (elapsed < 1_000) return

    acceptanceLog('input', 'mouse-move-summary', {
      events: this.mouseMoveLogCount,
      elapsedMs: elapsed,
      eventsPerSecond: Math.round((this.mouseMoveLogCount * 1_000 / elapsed) * 10) / 10,
      maxFPS: this.cat.model.maxFPS,
    })
    this.mouseMoveLogCount = 0
  }

  private logGamepadAxis(name: string, value: number): void {
    const now = Date.now()
    if (this.gamepadAxisLogCount === 0) this.gamepadAxisLogStartedAt = now
    this.gamepadAxisLogCount++
    this.gamepadAxisLogLastValue = value

    const elapsed = now - this.gamepadAxisLogStartedAt
    if (elapsed < 1_000) return

    acceptanceLog('gamepad', 'axis-summary', {
      events: this.gamepadAxisLogCount,
      elapsedMs: elapsed,
      eventsPerSecond: Math.round((this.gamepadAxisLogCount * 1_000 / elapsed) * 10) / 10,
      lastAxis: name,
      lastValue: this.gamepadAxisLogLastValue,
      maxFPS: this.cat.model.maxFPS,
    })
    this.gamepadAxisLogCount = 0
  }

  private handleDeviceEvent(event: DeviceEvent): void {
    if (event.kind === 'MouseMove') {
      this.logMouseMove()
      this.markInputActivity()
      this.renderer?.updateCursor(event.value as CursorPoint)
      return
    }

    const value = String(event.value)

    if (event.kind === 'KeyboardPress' || event.kind === 'KeyboardRelease') {
      if (event.kind === 'KeyboardPress') {
        if (this.pressedKeys.has(value)) return
        this.pressedKeys.add(value)
        acceptanceLog('input', 'key-down', {
          key: value,
          keyPresses: this.stats.todayKeyPresses + 1,
        })
        const supportedKey = this.getSupportedKey(value)
        if (supportedKey) this.renderer?.handlePress(supportedKey)
      } else {
        acceptanceLog('input', 'key-up', { key: value })
        this.pressedKeys.delete(value)
        const supportedKey = this.getSupportedKey(value)
        if (supportedKey) this.renderer?.handleRelease(supportedKey)
      }

      this.updateHands()
      return
    }

    if (event.kind === 'MousePress' || event.kind === 'MouseRelease') {
      if (event.kind === 'MousePress') {
        if (this.pressedMouseButtons.has(value)) return
        this.pressedMouseButtons.add(value)
        acceptanceLog('input', 'mouse-down', {
          button: value,
          mouseClicks: this.stats.todayMouseClicks + 1,
        })
        this.renderer?.handleMouseChange(value)
      } else {
        acceptanceLog('input', 'mouse-up', { button: value })
        this.pressedMouseButtons.delete(value)
        this.renderer?.handleMouseChange(value, false)
      }
    }
  }

  private handleGamepadEvent(event: GamepadEvent): void {
    const { kind, name, value } = event

    if (GAMEPAD_STICK_NAMES.has(name)) {
      this.logGamepadAxis(name, value)
      const side = name.startsWith('Left') ? 'left' : 'right'
      const axis = name.endsWith('X') ? 'x' : 'y'
      const stick = this.sticks[side]

      stick[axis] = value
      stick.moved = stick.x !== 0 || stick.y !== 0
      this.stickStates[name] = value
      this.renderer?.handleAxisChange(STICK_PARAMETERS[name], value)
      this.renderer?.setParameterValue(
        side === 'left' ? 'CatParamStickShowLeftHand' : 'CatParamStickShowRightHand',
        stick.moved || stick.pressed,
      )
      this.markInputActivity()

      this.updateHands()
      return
    }

    if (GAMEPAD_THUMB_NAMES.has(name)) {
      acceptanceLog('gamepad', 'thumb', { name, value })
      const side = name === 'LeftThumb' ? 'left' : 'right'
      const stick = this.sticks[side]
      stick.pressed = value !== 0
      this.renderer?.setParameterValue(
        side === 'left' ? 'CatParamStickLeftDown' : 'CatParamStickRightDown',
        stick.pressed,
      )
      this.renderer?.setParameterValue(
        side === 'left' ? 'CatParamStickShowLeftHand' : 'CatParamStickShowRightHand',
        stick.moved || stick.pressed,
      )
      this.updateHands()
      return
    }

    if (kind !== 'ButtonChanged') return

    if (value > 0) {
      if (this.pressedGamepadButtons.has(name)) return
      this.pressedGamepadButtons.add(name)
      acceptanceLog('gamepad', 'button-down', {
        button: name,
        gamepadPresses: this.stats.todayGamepadPresses + 1,
      })
      this.renderer?.handlePress(name)
    } else {
      acceptanceLog('gamepad', 'button-up', { button: name })
      this.pressedGamepadButtons.delete(name)
      this.renderer?.handleRelease(name)
    }
  }

  private getSupportedKey(key: string): string {
    const supportKeys = this.renderer?.supportKeyMap
    if (!supportKeys) return key

    let nextKey = key

    if (!supportKeys.has(nextKey) && key.startsWith('F')) {
      nextKey = key.replace(/F(\d+)/, 'Fn')
    }

    for (const modifier of ['Meta', 'Shift', 'Alt', 'Control']) {
      if (nextKey.startsWith(modifier) && !supportKeys.has(nextKey)) {
        nextKey = nextKey.replace(new RegExp(`^(${modifier}).*`), '$1')
      }
    }

    return nextKey
  }

  private updateHands(): void {
    const pressedPaths = [...(this.renderer?.getPressedKeyPaths().values() ?? [])]
    const directories = pressedPaths
      .map(path => path.split(sep()).at(-2) ?? '')
    const hasLeftKey = directories.some(directory => directory.startsWith('left'))
    const hasRightKey = directories.some(directory => directory.startsWith('right'))

    this.renderer?.handleKeyChange(true, this.sticks.left.moved || this.sticks.left.pressed || hasLeftKey)
    this.renderer?.handleKeyChange(false, this.sticks.right.moved || this.sticks.right.pressed || hasRightKey)
  }

  private handleCursorForHover(point: CursorPoint): void {
    if (!this.cat.window.hideOnHover) return

    const bounds = this.app.windowState[WINDOW_LABEL.MAIN]
    if (!bounds || bounds.x === undefined || bounds.y === undefined || bounds.width === undefined || bounds.height === undefined) {
      return
    }

    const isInside = isInRange(point.x, bounds.x, bounds.x + bounds.width)
      && isInRange(point.y, bounds.y, bounds.y + bounds.height)

    if (isInside === this.wasCursorInWindow) return

    if (this.hideOnHoverTimer) {
      clearTimeout(this.hideOnHoverTimer)
      this.hideOnHoverTimer = undefined
    }

    if (isInside) {
      this.hideOnHoverTimer = setTimeout(() => {
        document.body.style.opacity = '0'
        void this.appWindow.setIgnoreCursorEvents(true)
      }, Math.max(0, this.cat.window.hideOnHoverDelay * 1000))
    } else {
      document.body.style.opacity = 'unset'
      void this.appWindow.setIgnoreCursorEvents(this.cat.window.passThrough)
    }

    this.wasCursorInWindow = isInside
  }

  private setWindowPresented(visible: boolean): void {
    this.windowPresented = visible
    this.nativeRenderState = {
      ...this.nativeRenderState,
      visible,
      renderable: visible
        && !this.nativeRenderState.minimized
        && !this.nativeRenderState.occluded
        && !this.nativeRenderState.locked,
    }

    if (visible) {
      showWindow()
    } else {
      hideWindow()
    }

    this.updateRenderActive()
    this.scheduleTrayRefresh()
  }

  private updateRenderActive(): void {
    const active = this.cat.window.visible
      && this.nativeRenderState.renderable
      && document.visibilityState === 'visible'
      && !this.pageSuspended

    if (this.lastRenderActive !== active) {
      this.lastRenderActive = active
      acceptanceLog('render', 'active-changed', {
        active,
        settingVisible: this.cat.window.visible,
        native: this.nativeRenderState,
        pageVisibility: document.visibilityState,
        pageSuspended: this.pageSuspended,
        idle: this.idleMode,
        fps: this.idleMode
          ? Math.min(this.cat.model.maxFPS > 0 ? this.cat.model.maxFPS : 60, IDLE_FPS_CAP)
          : this.cat.model.maxFPS,
      })
    }

    this.renderer?.setRenderActive(active)
  }

  private markInputActivity(): void {
    this.lastInputTime = Date.now()
    if (this.idleMode) {
      this.idleMode = false
      this.updateMaxFPS()
      acceptanceLog('render', 'idle-exit', { fps: this.cat.model.maxFPS })
    }
  }

  private updateMaxFPS(): void {
    const configuredFPS = this.cat.model.maxFPS
    const baseFPS = configuredFPS > 0 ? configuredFPS : 60
    this.renderer?.setMaxFPS(this.idleMode ? Math.min(baseFPS, IDLE_FPS_CAP) : configuredFPS)
  }

  private startTimers(): void {
    this.idleTimer = setInterval(() => {
      if (!this.idleMode && Date.now() - this.lastInputTime >= IDLE_THRESHOLD) {
        this.idleMode = true
        this.updateMaxFPS()
        acceptanceLog('render', 'idle-enter', {
          fps: Math.min(this.cat.model.maxFPS > 0 ? this.cat.model.maxFPS : 60, IDLE_FPS_CAP),
        })
      }
    }, 5_000)
  }

  private refreshRuntimeViews(): void {
    this.ui.update(
      this.stats,
      this.buddy,
      this.model.currentModel?.mode ?? 'standard',
    )
  }

  private createSnapshot(): RuntimeSnapshot {
    return {
      cat: this.cat,
      general: this.general,
      model: this.model,
      shortcut: this.shortcut,
      stats: this.stats,
      buddy: this.buddy,
      app: this.app,
    }
  }

  private broadcastSnapshot(): void {
    void emit(RUNTIME_EVENT.SNAPSHOT, this.createSnapshot())
  }

  private emitMainWindowState(): void {
    void emit(
      RUNTIME_EVENT.WINDOW_STATE_CHANGED,
      this.app.windowState[WINDOW_LABEL.MAIN] ?? {},
    )
  }

  private async startBuddyRuntime(): Promise<void> {
    this.unlisteners.push(
      await listen<BuddyStatus>(NATIVE_EVENT.BUDDY_STATUS_CHANGED, ({ payload }) => {
        this.buddy.connected = payload.connected
        this.buddy.clientId = payload.client_id
        this.buddy.peers = payload.peers
        if (payload.connected) this.buddy.error = null
        this.emitBuddyChanged()
      }),
      await listen<PeerInfo[]>(NATIVE_EVENT.BUDDY_PEERS_UPDATED, ({ payload }) => {
        this.buddy.peers = payload
        this.emitBuddyChanged()
      }),
      await listen<string>(NATIVE_EVENT.BUDDY_ERROR, ({ payload }) => {
        this.buddy.error = payload
        this.emitBuddyChanged()
      }),
      await listen<BuddyReaction>(NATIVE_EVENT.BUDDY_REACTION, ({ payload }) => {
        this.ui.showBuddyReaction(payload.from_nickname, payload.emoji)
      }),
    )

    try {
      const status = await invoke<BuddyStatus>(RUNTIME_INVOKE.GET_BUDDY_STATUS)
      this.buddy.connected = status.connected
      this.buddy.clientId = status.client_id
      this.buddy.peers = status.peers
      this.emitBuddyChanged()
      const pending = await invoke<BuddyReaction[]>(RUNTIME_INVOKE.TAKE_BUDDY_REACTIONS)
      for (const reaction of pending) {
        this.ui.showBuddyReaction(reaction.from_nickname, reaction.emoji)
      }
    } catch {
      // The native worker owns reconnects and publishes later status changes.
    }
  }

  private emitBuddyChanged(): void {
    this.ui.update(
      this.stats,
      this.buddy,
      this.model.currentModel?.mode ?? 'standard',
    )
  }

  private scheduleSaveCat(): void {
    if (this.catSaveTimer) clearTimeout(this.catSaveTimer)

    this.catSaveTimer = setTimeout(() => {
      this.catSaveTimer = undefined
      void writeStore('cat', {
        ...this.cat,
        migrated: true,
      }).catch(cause => logError(`[pet-runtime] cat save failed: ${String(cause)}`))
    }, 250)
  }

  private scheduleSaveApp(): void {
    if (this.appSaveTimer) clearTimeout(this.appSaveTimer)

    this.appSaveTimer = setTimeout(() => {
      this.appSaveTimer = undefined
      void this.persistApp()
    }, 250)
  }

  private async persistApp(): Promise<void> {
    this.appStoreState.windowState = this.app.windowState
    await writeStore('app', this.appStoreState).catch(cause =>
      logError(`[pet-runtime] app save failed: ${String(cause)}`))
  }

  private async persistModel(): Promise<void> {
    await writeStore('model', this.model).catch(cause =>
      logError(`[pet-runtime] model save failed: ${String(cause)}`))
  }

  private async persistRuntimeState(): Promise<void> {
    await Promise.all([
      this.persistApp(),
      writeStore('cat', {
        ...this.cat,
        migrated: true,
      }).catch(cause => logError(`[pet-runtime] cat save failed: ${String(cause)}`)),
    ])
  }

  private async applyTrayVisibility(visible: boolean): Promise<void> {
    if (!visible) {
      const tray = await TrayIcon.getById(TRAY_ID)
      await tray?.setVisible(false)
      return
    }

    const tray = await this.ensureTray()
    await tray?.setVisible(true)
  }

  private async ensureTray(): Promise<TrayIcon | undefined> {
    const existing = await TrayIcon.getById(TRAY_ID)
    if (existing) {
      this.tray = existing
      return existing
    }

    const [appName, appVersion, menu] = await Promise.all([
      getName(),
      getVersion(),
      this.createTrayMenu(),
    ])
    const icon = await resolveResource(isMac ? 'assets/tray-mac.png' : 'assets/tray.png')
    const options: TrayIconOptions = {
      menu,
      icon,
      id: TRAY_ID,
      tooltip: `${appName} v${appVersion}`,
      iconAsTemplate: true,
      menuOnLeftClick: true,
    }

    this.tray = await TrayIcon.new(options)
    return this.tray
  }

  private scheduleTrayRefresh(): void {
    if (this.trayRefreshTimer) clearTimeout(this.trayRefreshTimer)

    this.trayRefreshTimer = setTimeout(() => {
      this.trayRefreshTimer = undefined
      void this.refreshTrayMenu()
    }, 100)
  }

  private async refreshTrayMenu(): Promise<void> {
    const tray = await TrayIcon.getById(TRAY_ID)
    if (!tray) return

    this.tray = tray
    await tray.setMenu(await this.createTrayMenu())
  }

  private async createTrayMenu(): Promise<Menu> {
    const appVersion = await getVersion()
    const items = await Promise.all([
      ...await this.getBaseMenuItems(),
      await PredefinedMenuItem.new({ item: 'Separator' }),
      await MenuItem.new({
        text: this.t('composables.useTray.checkUpdate', 'Check for updates'),
        action: () => {
          void this.openUpdateChecker()
        },
      }),
      await MenuItem.new({
        text: this.t('composables.useTray.openSource', 'Open source'),
        action: () => {
          void openUrl(GITHUB_LINK)
        },
      }),
      await PredefinedMenuItem.new({ item: 'Separator' }),
      await MenuItem.new({
        text: `v${appVersion}`,
        enabled: false,
      }),
      ...await this.getExitMenuItems(),
    ])

    return Menu.new({ items })
  }

  private async getBaseMenuItems() {
    const scaleItems = await this.getScaleMenuItems()
    const opacityItems = await this.getOpacityMenuItems()

    return await Promise.all([
      MenuItem.new({
        text: this.t('composables.useAppMenu.labels.preference', 'Preferences'),
        accelerator: isMac ? 'Cmd+,' : '',
        action: () => {
          void this.openPreference()
        },
      }),
      MenuItem.new({
        text: this.windowPresented
          ? this.t('composables.useAppMenu.labels.hideCat', 'Hide cat')
          : this.t('composables.useAppMenu.labels.showCat', 'Show cat'),
        action: () => {
          this.toggleCatPresentation()
        },
      }),
      await PredefinedMenuItem.new({ item: 'Separator' }),
      await CheckMenuItem.new({
        text: this.t('composables.useAppMenu.labels.passThrough', 'Click through'),
        checked: this.cat.window.passThrough,
        action: () => {
          this.cat.window.passThrough = !this.cat.window.passThrough
          this.applyCatSettings(this.cat, true, true)
        },
      }),
      await Submenu.new({
        text: this.t('composables.useAppMenu.labels.windowSize', 'Window size'),
        items: scaleItems,
      }),
      await Submenu.new({
        text: this.t('composables.useAppMenu.labels.opacity', 'Opacity'),
        items: opacityItems,
      }),
    ])
  }

  private async getScaleMenuItems() {
    const options = [50, 75, 100, 125, 150]
    const items = await Promise.all(options.map(option =>
      CheckMenuItem.new({
        text: `${option}%`,
        checked: this.cat.window.scale === option,
        action: () => {
          this.cat.window.scale = option
          this.applyCatSettings(this.cat, true, true)
        },
      })))

    if (!options.includes(this.cat.window.scale)) {
      items.unshift(await CheckMenuItem.new({
        text: `${this.cat.window.scale}%`,
        checked: true,
        enabled: false,
      }))
    }

    return items
  }

  private async getOpacityMenuItems() {
    const options = [25, 50, 75, 100]
    const items = await Promise.all(options.map(option =>
      CheckMenuItem.new({
        text: `${option}%`,
        checked: this.cat.window.opacity === option,
        action: () => {
          this.cat.window.opacity = option
          this.applyCatSettings(this.cat, true, true)
        },
      })))

    if (!options.includes(this.cat.window.opacity)) {
      items.unshift(await CheckMenuItem.new({
        text: `${this.cat.window.opacity}%`,
        checked: true,
        enabled: false,
      }))
    }

    return items
  }

  private async getExitMenuItems() {
    return await Promise.all([
      MenuItem.new({
        text: this.t('composables.useAppMenu.labels.restartApp', 'Restart app'),
        action: () => {
          void this.flushAndRelaunch()
        },
      }),
      MenuItem.new({
        text: this.t('composables.useAppMenu.labels.quitApp', 'Quit app'),
        accelerator: isMac ? 'Cmd+Q' : '',
        action: () => {
          void this.flushAndExit()
        },
      }),
    ])
  }

  private async handleContextMenu(event: MouseEvent): Promise<void> {
    event.preventDefault()
    if (event.shiftKey) return

    const items = await Promise.all([
      ...await this.getBaseMenuItems(),
      await PredefinedMenuItem.new({ item: 'Separator' }),
      ...await this.getExitMenuItems(),
    ])
    const menu = await Menu.new({ items })
    const restoreAlwaysOnTop = isWindows && this.cat.window.alwaysOnTop

    if (restoreAlwaysOnTop) setAlwaysOnTop(false)
    await menu.popup()
    if (restoreAlwaysOnTop) setAlwaysOnTop(true)
  }

  private toggleCatPresentation(): void {
    const nextVisible = !this.windowPresented
    this.cat.window.visible = nextVisible
    this.setWindowPresented(nextVisible)
    this.scheduleSaveCat()
    this.broadcastSnapshot()
  }

  private async openPreference(): Promise<void> {
    await invoke(RUNTIME_INVOKE.OPEN_PREFERENCE)
  }

  private async openUpdateChecker(): Promise<void> {
    if (this.settingsReady) {
      await emit(LISTEN_KEY.UPDATE_APP)
      return
    }

    this.pendingUpdateCheck = true
    try {
      await this.openPreference()
    } catch (cause) {
      this.pendingUpdateCheck = false
      await logError(`[pet-runtime] failed to open update checker: ${String(cause)}`)
    }
  }

  private syncUpdateCheckTimer(): void {
    if (!this.general.update.autoCheck) {
      if (this.updateCheckTimer) clearInterval(this.updateCheckTimer)
      this.updateCheckTimer = undefined
      return
    }

    if (this.updateCheckTimer) return

    this.updateCheckTimer = setInterval(() => {
      void this.runAutomaticUpdateCheck()
    }, UPDATE_CHECK_INTERVAL)
    void this.runAutomaticUpdateCheck()
  }

  private async runAutomaticUpdateCheck(): Promise<void> {
    if (this.updateCheckRunning) return

    this.updateCheckRunning = true
    try {
      const update = await checkForUpdate({
        timeout: 5_000,
        headers: {
          'X-AccessKey': UPGRADE_LINK_ACCESS_KEY,
        },
      })

      if (update) await this.openUpdateChecker()
    } catch {
      // Automatic checks are best-effort and should not interrupt the pet runtime.
    } finally {
      this.updateCheckRunning = false
    }
  }

  private async togglePreference(): Promise<void> {
    await invoke(RUNTIME_INVOKE.TOGGLE_PREFERENCE)
  }

  private async updateGlobalShortcuts(settings: ShortcutRuntimeSettings): Promise<void> {
    this.shortcut = settings
    await this.queueShortcutSync()
  }

  private async updateModelShortcuts(): Promise<void> {
    await this.queueShortcutSync()
  }

  private queueShortcutSync(): Promise<void> {
    const sync = this.shortcutSync
      .catch(() => {})
      .then(() => this.syncShortcuts())

    this.shortcutSync = sync
    return sync
  }

  private createDesiredShortcuts(): Map<string, RegisteredShortcut> {
    const desired = new Map<string, RegisteredShortcut>()

    for (const action of Object.keys(this.shortcut) as ShortcutAction[]) {
      const shortcut = this.shortcut[action]
      if (shortcut) {
        desired.set(`global:${action}`, {
          shortcut,
          callback: () => this.handleShortcutAction(action),
        })
      }
    }

    if (!this.cat.model.behavior) return desired

    const modelId = this.model.currentModel?.id
    if (!modelId) return desired

    for (const [groupName, motions] of this.model.currentMotions) {
      for (const [index, motion] of motions.entries()) {
        const id = `${modelId}:motion:${groupName}:${index}`
        const shortcut = this.model.shortcuts[id]
        if (shortcut) {
          desired.set(`model:${id}`, {
            shortcut,
            callback: () => this.renderer?.startMotion(motion),
          })
        }
      }
    }

    for (const [index] of this.model.currentExpressions.entries()) {
      const id = `${modelId}:expression:${index}`
      const shortcut = this.model.shortcuts[id]
      if (shortcut) {
        desired.set(`model:${id}`, {
          shortcut,
          callback: () => this.renderer?.setExpression(index),
        })
      }
    }

    return desired
  }

  private async syncShortcuts(): Promise<void> {
    const desired = this.createDesiredShortcuts()

    for (const [id, registered] of [...this.registeredShortcuts]) {
      const next = desired.get(id)
      if (next?.shortcut === registered.shortcut) {
        registered.callback = next.callback
        continue
      }

      if (await isRegistered(registered.shortcut).catch(() => false)) {
        await unregister(registered.shortcut).catch(() => {})
      }

      this.registeredShortcuts.delete(id)
    }

    for (const [id, binding] of desired) {
      if (this.registeredShortcuts.has(id)) continue

      if (await isRegistered(binding.shortcut).catch(() => false)) {
        await logError(`[pet-runtime] shortcut is already registered: ${binding.shortcut}`)
        continue
      }

      try {
        await register(binding.shortcut, (event) => {
          if (event.state === 'Released') return
          void binding.callback()
        })
        this.registeredShortcuts.set(id, binding)
      } catch (cause) {
        await logError(`[pet-runtime] failed to register shortcut ${binding.shortcut}: ${String(cause)}`)
      }
    }

    acceptanceLog('shortcuts', 'synced', {
      registered: this.registeredShortcuts.size,
      desired: desired.size,
      behaviorEnabled: this.cat.model.behavior,
    })
  }

  private async clearShortcuts(): Promise<void> {
    await this.shortcutSync.catch(() => {})

    for (const { shortcut } of this.registeredShortcuts.values()) {
      if (await isRegistered(shortcut).catch(() => false)) {
        await unregister(shortcut).catch(() => {})
      }
    }

    this.registeredShortcuts.clear()
  }

  private async handleShortcutAction(action: ShortcutAction): Promise<void> {
    switch (action) {
      case 'visibleCat':
        this.toggleCatPresentation()
        return
      case 'visiblePreference':
        await this.togglePreference()
        return
      case 'mirrorMode':
        this.cat.model.mirror = !this.cat.model.mirror
        break
      case 'penetrable':
        this.cat.window.passThrough = !this.cat.window.passThrough
        break
      case 'alwaysOnTop':
        this.cat.window.alwaysOnTop = !this.cat.window.alwaysOnTop
        break
    }

    this.applyCatSettings(this.cat, true, true)
  }

  private async requestSettingsFlush(): Promise<void> {
    if (!this.settingsReady) return

    const flushed = new Promise<void>((resolve) => {
      const timeout = setTimeout(() => {
        this.settingsFlushResolver = undefined
        resolve()
      }, 500)

      this.settingsFlushResolver = () => {
        clearTimeout(timeout)
        resolve()
      }
    })

    await emit(RUNTIME_EVENT.FLUSH_SETTINGS)
    await flushed
  }

  private async flushAndExit(): Promise<void> {
    await this.requestSettingsFlush()
    await this.persistRuntimeState()
    await invoke(RUNTIME_INVOKE.FLUSH_STATS).catch(cause =>
      logError(`[stats] exit flush failed: ${String(cause)}`))
    await exit(0)
  }

  private async flushAndRelaunch(): Promise<void> {
    await this.requestSettingsFlush()
    await this.persistRuntimeState()
    await invoke(RUNTIME_INVOKE.FLUSH_STATS).catch(cause =>
      logError(`[stats] relaunch flush failed: ${String(cause)}`))
    await relaunch()
  }

  private t(key: string, fallback: string): string {
    return translate(this.general.appearance.language, key, fallback)
  }

  private clearTimers(): void {
    if (this.updateCheckTimer) clearInterval(this.updateCheckTimer)
    if (this.idleTimer) clearInterval(this.idleTimer)
    if (this.catSaveTimer) clearTimeout(this.catSaveTimer)
    if (this.appSaveTimer) clearTimeout(this.appSaveTimer)
    if (this.trayRefreshTimer) clearTimeout(this.trayRefreshTimer)
    if (this.hideOnHoverTimer) clearTimeout(this.hideOnHoverTimer)
  }
}
