import type { LiteralUnion } from 'type-fest'

import { computed, reactive, watch } from 'vue'

import { LISTEN_KEY } from '@/constants'
import live2d from '@/utils/live2d'

import { useModel } from './useModel'
import { useTauriListen } from './useTauriListen'

type GamepadEventName = LiteralUnion<'LeftStickX' | 'LeftStickY' | 'RightStickX' | 'RightStickY' | 'LeftThumb' | 'RightThumb', string>

interface GamepadEvent {
  kind: 'ButtonChanged' | 'AxisChanged'
  name: GamepadEventName
  value: number
}

interface StickState {
  x: number
  y: number
  moved: boolean
  pressed: boolean
}

interface Sticks {
  left: StickState
  right: StickState
}

const INITIAL_STICK_STATE: StickState = { x: 0, y: 0, moved: false, pressed: false }

const STICK_AXES: Record<string, keyof Sticks> = {
  LeftStickX: 'left',
  LeftStickY: 'left',
  RightStickX: 'right',
  RightStickY: 'right',
}

const STICK_PARAMETERS: Record<string, string> = {
  LeftStickX: 'CatParamStickLX',
  LeftStickY: 'CatParamStickLY',
  RightStickX: 'CatParamStickRX',
  RightStickY: 'CatParamStickRY',
}

export function useGamepad() {
  const { handlePress, handleRelease, handleAxisChange } = useModel()
  const sticks = reactive<Sticks>({
    left: { ...INITIAL_STICK_STATE },
    right: { ...INITIAL_STICK_STATE },
  })

  const stickActive = computed(() => ({
    left: sticks.left.moved || sticks.left.pressed,
    right: sticks.right.moved || sticks.right.pressed,
  }))

  watch(sticks.left, ({ x, y, moved, pressed }) => {
    sticks.left.moved = x !== 0 || y !== 0

    live2d.setParameterValue('CatParamStickShowLeftHand', moved || pressed)
  }, { deep: true })

  watch(sticks.right, ({ x, y, moved, pressed }) => {
    sticks.right.moved = x !== 0 || y !== 0

    live2d.setParameterValue('CatParamStickShowRightHand', moved || pressed)
  }, { deep: true })

  useTauriListen<GamepadEvent>(LISTEN_KEY.GAMEPAD_CHANGED, ({ payload }) => {
    const { kind, name, value } = payload

    const stickSide = STICK_AXES[name]

    if (stickSide) {
      const stick = sticks[stickSide]
      const axis = name.endsWith('X') ? 'x' : 'y'

      stick[axis] = value

      return handleAxisChange(STICK_PARAMETERS[name], value)
    }

    if (name === 'LeftThumb' || name === 'RightThumb') {
      const stick = sticks[name === 'LeftThumb' ? 'left' : 'right']
      stick.pressed = value !== 0

      return live2d.setParameterValue(name === 'LeftThumb' ? 'CatParamStickLeftDown' : 'CatParamStickRightDown', value !== 0)
    }

    if (kind !== 'ButtonChanged') return

    if (value > 0) {
      return handlePress(name)
    }

    return handleRelease(name)
  })

  return {
    stickActive,
  }
}
