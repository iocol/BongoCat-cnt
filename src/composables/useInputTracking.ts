import { invoke } from '@tauri-apps/api/core'
import { onMounted } from 'vue'

import { INVOKE_KEY, LISTEN_KEY } from '@/constants'
import { useStatsStore } from '@/stores/stats'

import { useTauriListen } from './useTauriListen'

interface KeyboardEvent {
  kind: 'KeyboardPress' | 'KeyboardRelease'
  value: string
}

interface MouseButtonEvent {
  kind: 'MousePress' | 'MouseRelease'
  value: string
}

interface GamepadEvent {
  kind: 'ButtonChanged' | 'AxisChanged'
  name: string
  value: number
}

const GAMEPAD_STICK_NAMES = new Set(['LeftStickX', 'LeftStickY', 'RightStickX', 'RightStickY'])
const GAMEPAD_THUMB_NAMES = new Set(['LeftThumb', 'RightThumb'])

export function useInputTracking() {
  const statsStore = useStatsStore()
  const pressedKeys = new Set<string>()
  const pressedMouse = new Set<string>()
  const pressedGamepadButtons = new Set<string>()
  const stickStates: Record<string, number> = {}

  const startTracking = () => {
    invoke(INVOKE_KEY.START_DEVICE_LISTENING)
    invoke(INVOKE_KEY.START_GAMEPAD_LISTING)
  }

  useTauriListen<KeyboardEvent | MouseButtonEvent>(LISTEN_KEY.DEVICE_CHANGED, ({ payload }) => {
    const { kind, value } = payload

    if (kind === 'KeyboardPress' || kind === 'KeyboardRelease') {
      if (kind === 'KeyboardPress') {
        if (pressedKeys.has(value)) return

        pressedKeys.add(value)
        statsStore.incrementKeyPress()
      } else {
        pressedKeys.delete(value)
      }

      return
    }

    if (kind === 'MousePress' || kind === 'MouseRelease') {
      if (kind === 'MousePress') {
        if (pressedMouse.has(value)) return

        pressedMouse.add(value)
        statsStore.incrementMouseClick()
      } else {
        pressedMouse.delete(value)
      }
    }
  })

  useTauriListen<GamepadEvent>(LISTEN_KEY.GAMEPAD_CHANGED, ({ payload }) => {
    const { name, value } = payload

    if (GAMEPAD_STICK_NAMES.has(name)) {
      stickStates[name] = value

      if (value !== 0) {
        statsStore.notifyGamepadStickActivity()
      } else if (Object.values(stickStates).every(v => v === 0)) {
        statsStore.stopGamepadStickTimer()
      }

      return
    }

    if (GAMEPAD_THUMB_NAMES.has(name)) return

    if (value !== 0) {
      if (pressedGamepadButtons.has(name)) return

      pressedGamepadButtons.add(name)
      statsStore.incrementGamepadPress()
    } else {
      pressedGamepadButtons.delete(name)
    }
  })

  onMounted(() => {
    startTracking()
  })

  return {
    startTracking,
  }
}
