import { invoke } from '@tauri-apps/api/core'

import { INVOKE_KEY, LISTEN_KEY } from '@/constants'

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

export function useInputTracking() {
  const startTracking = () => {
    invoke(INVOKE_KEY.START_DEVICE_LISTENING)
    invoke(INVOKE_KEY.START_GAMEPAD_LISTING)
  }

  // Counting is owned by the native stats worker. Keeping these listeners on
  // the legacy entry point ensures input dispatch still starts if it is loaded.
  useTauriListen<KeyboardEvent | MouseButtonEvent>(LISTEN_KEY.DEVICE_CHANGED, () => {})
  useTauriListen<GamepadEvent>(LISTEN_KEY.GAMEPAD_CHANGED, () => {})

  return {
    startTracking,
  }
}
