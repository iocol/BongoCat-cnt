import { info } from '@tauri-apps/plugin-log'

const ACCEPTANCE_LOG_ENABLED = import.meta.env.VITE_ACCEPTANCE_LOG === '1'

function formatDetails(details: unknown): string {
  if (details === undefined) return ''

  try {
    return ` ${JSON.stringify(details)}`
  } catch {
    return ` ${String(details)}`
  }
}

export function acceptanceLog(scope: string, event: string, details?: unknown): void {
  if (!ACCEPTANCE_LOG_ENABLED) return

  void info(`[acceptance][${scope}] ${event}${formatDetails(details)}`).catch(() => {})
}
