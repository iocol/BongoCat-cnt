import { defineStore } from 'pinia'
import { reactive, ref } from 'vue'

export interface DailyRecord {
  keyPresses: number
  mouseClicks: number
  activeSeconds: number
  gamepadPresses: number
  gamepadStickSeconds: number
}

export interface StatsStore {
  display: {
    visible: boolean
    position: 'top-left' | 'top-right' | 'bottom-left' | 'bottom-right'
  }
}

/**
 * Read-only projection of the counts owned by the native stats worker.
 * Pages must never increment, archive, or persist these values.
 */
export const useStatsStore = defineStore('stats', () => {
  const display = reactive<StatsStore['display']>({
    visible: true,
    position: 'bottom-left',
  })
  const todayDate = ref('')
  const todayActiveSeconds = ref(0)
  const todayKeyPresses = ref(0)
  const todayMouseClicks = ref(0)
  const todayGamepadPresses = ref(0)
  const todayGamepadStickSeconds = ref(0)
  const lastKeyPresses = ref(0)
  const lastMouseClicks = ref(0)
  const lastGamepadPresses = ref(0)
  const dailyRecords = reactive<Record<string, DailyRecord>>({})
  const resetRevision = ref(0)

  const getLocalDateString = () => {
    const now = new Date()
    return `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, '0')}-${String(now.getDate()).padStart(2, '0')}`
  }

  const resetAll = () => {
    resetRevision.value++
  }

  const init = () => {}

  return {
    display,
    todayDate,
    todayActiveSeconds,
    todayKeyPresses,
    todayMouseClicks,
    todayGamepadPresses,
    todayGamepadStickSeconds,
    lastKeyPresses,
    lastMouseClicks,
    lastGamepadPresses,
    dailyRecords,
    resetRevision,
    getLocalDateString,
    resetAll,
    init,
  }
})
