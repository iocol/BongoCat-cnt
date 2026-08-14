import { copyFile, exists, mkdir, readDir, readTextFile } from '@tauri-apps/plugin-fs'
import { error, warn } from '@tauri-apps/plugin-log'
import { getStoreCollectionPath } from '@tauri-store/pinia'

import { join } from './path'

const STORE_ID = 'stats'
const BACKUP_SUFFIX = '.bak'

const isFiniteNumber = (value: unknown): value is number => typeof value === 'number' && Number.isFinite(value)

function isValidDateString(value: unknown): value is string {
  return typeof value === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(value)
}

function isValidDailyRecord(record: unknown): boolean {
  if (!record || typeof record !== 'object') return false
  const { keyPresses, mouseClicks, activeSeconds } = record as Record<string, unknown>
  return [keyPresses, mouseClicks, activeSeconds].every(isFiniteNumber)
}

function backupPathFor(filePath: string): string {
  return `${filePath}${BACKUP_SUFFIX}`
}

async function collectStoreFilePaths(dir: string): Promise<string[]> {
  const entries = await readDir(dir)
  return entries
    .filter(entry => entry.isFile && entry.name.endsWith('.json'))
    .map(entry => join(dir, entry.name))
}

async function findStatsStoreFile(dir: string): Promise<string | undefined> {
  const filePath = join(dir, `${STORE_ID}.json`)
  if (await exists(filePath)) return filePath
  const files = await collectStoreFilePaths(dir)
  for (const candidate of files) {
    try {
      const raw = await readTextFile(candidate)
      const data = JSON.parse(raw)
      if (data && typeof data === 'object' && STORE_ID in data) return candidate
    } catch {
      // ignore unreadable files
    }
  }
  return undefined
}

async function restoreFromBackup(filePath: string): Promise<boolean> {
  const backupFile = backupPathFor(filePath)
  if (!(await exists(backupFile))) return false
  await copyFile(backupFile, filePath)
  return true
}

export async function ensureStatsStoreBackup(): Promise<void> {
  try {
    const collectionPath = await getStoreCollectionPath()
    if (!(await exists(collectionPath))) {
      await mkdir(collectionPath, { recursive: true })
      return
    }
    const statsFile = await findStatsStoreFile(collectionPath)
    if (!statsFile) return
    const backupFile = backupPathFor(statsFile)
    if (!(await exists(backupFile))) {
      await copyFile(statsFile, backupFile)
    }
  } catch (cause) {
    await warn(`[store-guard] backup skipped: ${String(cause)}`)
  }
}

export async function validateStatsStoreOrRollback(): Promise<void> {
  try {
    const collectionPath = await getStoreCollectionPath()
    if (!(await exists(collectionPath))) return
    const statsFile = await findStatsStoreFile(collectionPath)
    if (!statsFile) return

    const raw = await readTextFile(statsFile)
    let data: unknown
    try {
      data = JSON.parse(raw)
    } catch {
      await error('[store-guard] stats store file is not valid JSON, rolling back')
      const restored = await restoreFromBackup(statsFile)
      if (!restored) await warn('[store-guard] no backup available for rollback')
      return
    }

    if (!data || typeof data !== 'object') {
      await error('[store-guard] stats store file has invalid structure, rolling back')
      await restoreFromBackup(statsFile)
      return
    }

    const state = data as Record<string, unknown>

    if (!isValidDateString(state.todayDate)) {
      await error('[store-guard] stats store todayDate is invalid, rolling back')
      await restoreFromBackup(statsFile)
      return
    }

    const numericKeys = ['todayActiveSeconds', 'todayKeyPresses', 'todayMouseClicks', 'todayGamepadPresses', 'todayGamepadStickSeconds', 'lastKeyPresses', 'lastMouseClicks', 'lastGamepadPresses'] as const
    for (const key of numericKeys) {
      if (!isFiniteNumber(state[key])) {
        await error(`[store-guard] stats store field ${key} is invalid, rolling back`)
        await restoreFromBackup(statsFile)
        return
      }
    }

    if (state.dailyRecords && typeof state.dailyRecords === 'object') {
      for (const [date, record] of Object.entries(state.dailyRecords as Record<string, unknown>)) {
        if (!isValidDateString(date) || !isValidDailyRecord(record)) {
          await error(`[store-guard] stats store dailyRecords entry ${date} is invalid, rolling back`)
          await restoreFromBackup(statsFile)
          return
        }
      }
    } else if (state.dailyRecords !== undefined) {
      await error('[store-guard] stats store dailyRecords is not an object, rolling back')
      await restoreFromBackup(statsFile)
    }
  } catch (cause) {
    await error(`[store-guard] validation failed: ${String(cause)}`)
  }
}
