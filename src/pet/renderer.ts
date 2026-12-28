import type { Monitor } from '@tauri-apps/api/window'
import type { ExpressionInfo, MotionInfo } from 'easy-live2d'

import { convertFileSrc } from '@tauri-apps/api/core'
import { LogicalSize, PhysicalPosition, PhysicalSize } from '@tauri-apps/api/dpi'
import { sep } from '@tauri-apps/api/path'
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import { exists, readDir } from '@tauri-apps/plugin-fs'
import { error as logError } from '@tauri-apps/plugin-log'
import { Ticker } from 'pixi.js'

import type {
  CatRuntimeSettings,
  ModelDescriptor,
  ModelRuntimeSettings,
} from '@/runtime/protocol'
import type { ModelSize } from '@/utils/live2d'

import { acceptanceLog } from '@/runtime/acceptanceLog'
import { isImage } from '@/utils/is'
import live2d from '@/utils/live2d'
import { getCursorMonitor } from '@/utils/monitor'
import { join } from '@/utils/path'
import { isMac } from '@/utils/platform'

import type { PetUi } from './ui'

export interface CursorPoint {
  x: number
  y: number
}

interface RendererCallbacks {
  onCursorMove: (point: CursorPoint) => void
  onLoadingChanged: (loading: boolean) => void
  onModelLoaded: (
    model: ModelDescriptor,
    motions: Array<[string, MotionInfo[]]>,
    expressions: ExpressionInfo[],
  ) => void
  onModelReady: (ready: boolean) => void
  onScaleChanged: (scale: number) => void
}

const CURSOR_SMOOTHING_MS = 12

export class PetRenderer {
  private readonly appWindow = getCurrentWebviewWindow()
  private readonly cursorTicker = (ticker: Ticker) => this.tickCursor(ticker)
  private readonly supportKeys = new Map<string, string>()
  private readonly pressedKeys = new Map<string, string>()

  private cat: CatRuntimeSettings
  private modelSize?: ModelSize
  private cursorTarget?: CursorPoint
  private smoothedCursor?: CursorPoint
  private cursorMonitor?: Monitor
  private cursorApplyRevision = 0
  private cursorLogAt = 0
  private scaleFactor = 1
  private cursorFrameRegistered = false
  private renderActive = true
  private scalingWindow = false
  private resizeTimer?: ReturnType<typeof setTimeout>
  private loadRevision = 0
  private loadChain = Promise.resolve()

  constructor(
    private readonly ui: PetUi,
    cat: CatRuntimeSettings,
    private readonly callbacks: RendererCallbacks,
  ) {
    this.cat = cat
    this.applyCat(cat)

    this.ui.surface.addEventListener('mousedown', this.handleMouseDown)
    window.addEventListener('mousemove', this.handleMouseMoveForScale)
    window.addEventListener('mouseup', this.handleMouseUp)
    window.addEventListener('resize', this.handleWindowResize)
    void this.appWindow.onScaleChanged(({ payload }) => {
      if (!isMac) return
      this.scaleFactor = payload.scaleFactor
    })
    if (isMac) {
      void this.appWindow.scaleFactor().then((value) => {
        this.scaleFactor = value
      })
    }
  }

  get supportKeyMap(): ReadonlyMap<string, string> {
    return this.supportKeys
  }

  getPressedKeyPaths(): ReadonlyMap<string, string> {
    return this.pressedKeys
  }

  applyCat(cat: CatRuntimeSettings): void {
    this.cat = cat
    this.ui.applyCatWindow(cat)
    live2d.setMotionSoundEnabled(cat.model.motionSound)
    live2d.setMaxFPS(cat.model.maxFPS)
    this.applyCursorFrame()

    if (this.modelSize) {
      this.applyWindowSize(cat.window.scale)
    }
  }

  setMaxFPS(fps: number): void {
    live2d.setMaxFPS(fps)
  }

  startMotion(motion: MotionInfo): void {
    live2d.startMotion(motion)
  }

  setExpression(index: number): void {
    live2d.setExpression(index)
  }

  setRenderActive(active: boolean): void {
    if (this.renderActive === active) return

    this.renderActive = active
    document.body.classList.toggle('render-paused', !active)
    this.applyCursorFrame()

    if (active) {
      live2d.resume()
    } else {
      live2d.pause()
    }
  }

  loadModel(settings: ModelRuntimeSettings): Promise<void> {
    const revision = ++this.loadRevision
    const model = settings.currentModel

    this.loadChain = this.loadChain
      .then(() => this.performLoad(model, revision))
      .catch((cause) => {
        this.callbacks.onLoadingChanged(false)
        this.callbacks.onModelReady(false)
        void logError(`[pet-renderer] failed to load model: ${String(cause)}`)
      })

    return this.loadChain
  }

  updateCursor(point: CursorPoint): void {
    this.cursorTarget = point
  }

  handlePress(key: string): void {
    const path = this.supportKeys.get(key)
    if (!path) return

    const directoryName = path.split(sep()).at(-2)
    if (!directoryName) return

    const previousKey = [...this.pressedKeys.entries()]
      .find(([, pressedPath]) => pressedPath.includes(directoryName))?.[0]

    if (previousKey) this.handleRelease(previousKey)

    this.pressedKeys.set(key, path)
    this.ui.setKeyImage(key, convertFileSrc(path))
  }

  handleRelease(key: string): void {
    this.pressedKeys.delete(key)
    this.ui.removeKeyImage(key)
  }

  handleKeyChange(isLeft: boolean, pressed: boolean): void {
    const id = isLeft ? 'CatParamLeftHandDown' : 'CatParamRightHandDown'
    live2d.setParameterValue(id, pressed)
  }

  handleMouseChange(key: string, pressed = true): void {
    const id = key === 'Left' ? 'ParamMouseLeftDown' : 'ParamMouseRightDown'
    live2d.setParameterValue(id, pressed)
  }

  setParameterValue(id: string, value: number | boolean): void {
    live2d.setParameterValue(id, value)
  }

  handleAxisChange(id: string, value: number): void {
    const range = live2d.getParameterValueRange(id)
    if (!range || range.min == null || range.max == null) return

    live2d.setParameterValue(id, Math.max(range.min, value * range.max))
  }

  destroy(): void {
    if (this.resizeTimer) clearTimeout(this.resizeTimer)
    window.removeEventListener('resize', this.handleWindowResize)
    window.removeEventListener('mousemove', this.handleMouseMoveForScale)
    window.removeEventListener('mouseup', this.handleMouseUp)
    this.applyCursorFrame(false)
    live2d.destroy()
  }

  private async performLoad(
    model: ModelDescriptor | undefined,
    revision: number,
  ): Promise<void> {
    if (revision !== this.loadRevision) return

    this.callbacks.onLoadingChanged(true)
    this.callbacks.onModelReady(false)

    if (!model) {
      this.callbacks.onLoadingChanged(false)
      return
    }

    const { width, height, motions, expressions } = await live2d.load(model.path)

    if (revision !== this.loadRevision) return

    const nextMotions = Object.entries(motions)

    this.modelSize = { width, height }
    this.supportKeys.clear()
    this.pressedKeys.clear()
    this.ui.clearKeyImages()

    const resourcePath = join(model.path, 'resources')
    const backgroundPath = join(resourcePath, 'background.png')
    const backgroundExists = await exists(backgroundPath)

    this.ui.setBackground(backgroundExists ? convertFileSrc(backgroundPath) : undefined)

    for (const groupName of ['left-keys', 'right-keys']) {
      const groupPath = join(resourcePath, groupName)
      const files = await readDir(groupPath).catch(() => [])

      for (const file of files) {
        if (!isImage(file.name)) continue

        const keyName = file.name.split('.')[0]
        if (keyName) this.supportKeys.set(keyName, join(groupPath, file.name))
      }
    }

    this.applyWindowSize(this.cat.window.scale)
    live2d.resizeModel(this.modelSize)
    this.callbacks.onModelLoaded(model, nextMotions, expressions)
    this.callbacks.onModelReady(true)
    this.callbacks.onLoadingChanged(false)
  }

  private applyWindowSize(scale: number): void {
    if (!this.modelSize) return

    const { width, height } = this.modelSize
    void this.appWindow.setSize(new PhysicalSize({
      width: Math.round(width * (scale / 100)),
      height: Math.round(height * (scale / 100)),
    }))
  }

  private readonly handleWindowResize = (): void => {
    if (this.resizeTimer) clearTimeout(this.resizeTimer)

    this.resizeTimer = setTimeout(() => {
      void this.handleResize()
    }, 100)
  }

  private async handleResize(): Promise<void> {
    if (!this.modelSize) return

    live2d.resizeModel(this.modelSize)

    const { width, height } = this.modelSize
    const currentRatio = Math.round((innerWidth / innerHeight) * 10) / 10
    const modelRatio = Math.round((width / height) * 10) / 10

    if (currentRatio !== modelRatio) {
      await this.appWindow.setSize(new LogicalSize({
        width: innerWidth,
        height: Math.ceil(innerWidth * (height / width)),
      }))
    }

    const size = await this.appWindow.size()
    const scale = Math.round((size.width / width) * 100)

    if (scale !== this.cat.window.scale) {
      this.cat.window.scale = scale
      this.callbacks.onScaleChanged(scale)
    }
  }

  private applyCursorFrame(enabled = true): void {
    const shouldRegister = enabled && this.renderActive && !this.cat.model.ignoreMouse

    if (shouldRegister && !this.cursorFrameRegistered) {
      Ticker.shared.add(this.cursorTicker)
      this.cursorFrameRegistered = true
      return
    }

    if (this.cursorFrameRegistered && !shouldRegister) {
      Ticker.shared.remove(this.cursorTicker)
      this.cursorFrameRegistered = false
    }
  }

  private tickCursor(ticker: Ticker): void {
    const destination = this.cursorTarget
    if (!destination) return

    const current = this.smoothedCursor ?? destination
    const alpha = 1 - Math.exp(-Math.max(0, ticker.deltaMS) / CURSOR_SMOOTHING_MS)
    const x = current.x + (destination.x - current.x) * alpha
    const y = current.y + (destination.y - current.y) * alpha

    if (Math.hypot(destination.x - x, destination.y - y) < 0.5) {
      this.smoothedCursor = { ...destination }
    } else {
      this.smoothedCursor = { x, y }
    }

    this.applyCursorPosition(this.smoothedCursor)
  }

  private applyCursorPosition(cursorPoint: CursorPoint): void {
    const revision = ++this.cursorApplyRevision
    const physicalPoint = new PhysicalPosition(
      cursorPoint.x * this.scaleFactor,
      cursorPoint.y * this.scaleFactor,
    )

    if (this.cursorMonitor && this.isInsideMonitor(physicalPoint, this.cursorMonitor)) {
      this.applyCursorPositionToMonitor(physicalPoint, this.cursorMonitor)
      return
    }

    void getCursorMonitor(physicalPoint).then((monitor) => {
      if (!monitor || revision !== this.cursorApplyRevision) return

      this.cursorMonitor = monitor
      this.applyCursorPositionToMonitor(physicalPoint, monitor)
    })
  }

  private isInsideMonitor(point: PhysicalPosition, monitor: Monitor): boolean {
    const { position, size } = monitor

    return point.x >= position.x
      && point.x < position.x + size.width
      && point.y >= position.y
      && point.y < position.y + size.height
  }

  private applyCursorPositionToMonitor(
    physicalPoint: PhysicalPosition,
    monitor: Monitor,
  ): void {
    this.callbacks.onCursorMove({
      x: physicalPoint.x,
      y: physicalPoint.y,
    })

    const { size, position } = monitor
    const xRatio = (physicalPoint.x - position.x) / size.width
    const yRatio = (physicalPoint.y - position.y) / size.height
    const appliedValues: Record<string, number> = {}

    for (const id of [
      'ParamMouseX',
      'ParamMouseY',
      'ParamAngleX',
      'ParamAngleY',
      'ParamAngleZ',
      'ParamEyeBallX',
      'ParamEyeBallY',
    ]) {
      const range = live2d.getParameterValueRange(id)
      if (!range || range.min == null || range.max == null) continue

      const { min, max } = range
      let value: number

      if (id.endsWith('Z')) {
        value = (1 - 2 * xRatio) * (1 - 2 * yRatio) * min
      } else {
        const ratio = id.endsWith('X') ? xRatio : yRatio
        value = max - ratio * (max - min)
      }

      if (!id.endsWith('Y') && this.cat.model.mouseMirror) {
        value *= -1
      }

      appliedValues[id] = Math.round(value * 10_000) / 10_000
      live2d.setParameterValue(id, value)
    }

    const now = Date.now()
    if (now - this.cursorLogAt < 500) return

    this.cursorLogAt = now
    acceptanceLog('cursor', 'apply', {
      target: this.cursorTarget,
      applied: { x: physicalPoint.x, y: physicalPoint.y },
      monitor: { size, position },
      values: appliedValues,
    })
  }

  private readonly handleMouseDown = (event: MouseEvent): void => {
    if (event.button === 2 && event.shiftKey) {
      event.preventDefault()
      this.scalingWindow = true
      return
    }

    if (event.button === 0) {
      void this.appWindow.startDragging()
    }
  }

  private readonly handleMouseMoveForScale = (event: MouseEvent): void => {
    if (!this.scalingWindow && !(event.buttons === 2 && event.shiftKey)) return

    event.preventDefault()
    const delta = (event.movementX + event.movementY) * 0.5
    const nextScale = Math.max(10, Math.min(this.cat.window.scale + delta, 500))
    const roundedScale = Math.round(nextScale)

    if (roundedScale === this.cat.window.scale) return

    this.cat.window.scale = roundedScale
    this.applyWindowSize(roundedScale)
    this.callbacks.onScaleChanged(roundedScale)
  }

  private readonly handleMouseUp = (): void => {
    this.scalingWindow = false
  }
}
