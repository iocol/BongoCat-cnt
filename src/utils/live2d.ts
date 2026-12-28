import type { MotionInfo } from 'easy-live2d'

import { convertFileSrc } from '@tauri-apps/api/core'
import { readDir, readTextFile } from '@tauri-apps/plugin-fs'
import { Config, CubismSetting, Live2DSprite, Priority } from 'easy-live2d'
import { groupBy } from 'es-toolkit/compat'
import JSON5 from 'json5'
import { Application, Ticker } from 'pixi.js'

import { join } from './path'

Config.MouseFollow = false
// CPU side: halve the default ticker speed so heavy-I/O or
// GC-pause machines don't spend every frame inside Live2D updates.
Ticker.shared.maxFPS = 30

export interface ModelSize {
  width: number
  height: number
}

class Live2d {
  private app: Application | null = null
  private paused = false
  public model: Live2DSprite | null = null

  constructor() { }

  private async initApp(): Promise<void> {
    if (this.app) return

    const view = document.getElementById('live2dCanvas') as HTMLCanvasElement
    const app = new Application()

    await app.init({
      view,
      resizeTo: window,
      backgroundAlpha: 0,
      autoDensity: false,
      autoStart: false,
      sharedTicker: true,
      // GPU side: use real screen pixels on HiDPI displays,
      // but at most 1.25× so old GPUs aren't pushed to 2×+ fill-rate.
      resolution: Math.min(window.devicePixelRatio, 1.25),
    })

    this.app = app
    if (!this.paused) Ticker.shared.start()
  }

  public async load(path: string) {
    await this.initApp()

    this.destroy()

    const files = await readDir(path)

    const modelFile = files.find(file => file.name.endsWith('.model3.json'))

    if (!modelFile) {
      throw new Error('Live2D model file was not found')
    }

    const modelPath = join(path, modelFile.name)

    const modelJSON = JSON5.parse(await readTextFile(modelPath))

    const modelSetting = new CubismSetting({
      modelJSON,
    })

    modelSetting.redirectPath(({ file }) => {
      return convertFileSrc(join(path, file))
    })

    this.model = new Live2DSprite({
      modelSetting,
      ticker: Ticker.shared,
    })

    this.app?.stage.addChild(this.model)

    await this.model.ready

    const { width, height } = this.model

    const motions = groupBy(this.model.getMotions(), 'group')
    const expressions = this.model.getExpressions()

    return {
      width,
      height,
      motions,
      expressions,
    }
  }

  public destroy() {
    if (!this.model) return

    this.model.stopVoice()
    this.model.releaseMotions()
    this.model.releaseExpressions()
    this.model.removeFromParent()
    this.model.destroy({ texture: true, textureSource: true })

    this.model = null
  }

  public resizeModel(modelSize: ModelSize) {
    if (!this.model) return

    const { width, height } = modelSize

    const scaleX = innerWidth / width
    const scaleY = innerHeight / height
    const scale = Math.min(scaleX, scaleY)

    this.model.scale.set(scale)
    this.model.x = innerWidth / 2
    this.model.y = innerHeight / 2
    this.model.anchor.set(0.5)
  }

  public startMotion(motion: MotionInfo) {
    return this.model?.startMotion({
      ...motion,
      priority: Priority.Normal,
    })
  }

  public setExpression(index: number) {
    return this.model?.setExpression({ index })
  }

  public getParameterValueRange(id: string) {
    return this.model?.getParameterValueRangeById(id)
  }

  public setParameterValue(id: string, value: number | boolean) {
    return this.model?.setParameterValueById(id, Number(value))
  }

  public setMotionSoundEnabled(enabled: boolean) {
    Config.MotionSound = enabled
  }

  public setMaxFPS(fps: number) {
    Ticker.shared.maxFPS = fps
  }

  /** Stop the render loop when window is hidden or unfocused */
  public pause() {
    if (this.paused) return
    this.paused = true
    Ticker.shared.stop()
  }

  /** Resume the render loop */
  public resume() {
    if (!this.paused) return
    this.paused = false
    Ticker.shared.start()
  }
}

const live2d = new Live2d()

export default live2d
