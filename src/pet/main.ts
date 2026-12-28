import { confirm } from '@tauri-apps/plugin-dialog'
import { error as logError } from '@tauri-apps/plugin-log'
import { exit } from '@tauri-apps/plugin-process'

import { isRunningAsAdministrator } from '@/plugins/adminStatus'

import { loadPetSettings } from './config'
import { translate } from './i18n'
import { PetRuntime } from './runtime'
import { PetUi } from './ui'
import './style.css'

async function bootstrap(): Promise<void> {
  const settings = await loadPetSettings()
  const language = settings.general.appearance.language
  const isAdmin = await isRunningAsAdministrator().catch(() => true)

  if (!isAdmin) {
    await confirm(
      translate(language, 'pages.preference.general.hints.administratorPermissionGuide'),
      {
        title: translate(language, 'pages.preference.general.labels.administratorPermission'),
        kind: 'warning',
      },
    )
    await exit(0)
    return
  }

  const root = document.querySelector<HTMLElement>('#pet-app')
  if (!root) throw new Error('Pet root element was not found')

  const ui = new PetUi(root, settings.stats, settings.buddy, language)
  const runtime = new PetRuntime(ui, settings)

  window.addEventListener('beforeunload', () => {
    void runtime.dispose()
  })

  await runtime.start()
}

window.addEventListener('unhandledrejection', (event) => {
  void logError(`[pet] unhandled rejection: ${String(event.reason)}`)
})

bootstrap().catch((cause) => {
  void logError(`[pet] startup failed: ${String(cause)}`)
  const root = document.querySelector<HTMLElement>('#pet-app')
  if (root) {
    root.textContent = `BongoCat startup failed: ${String(cause)}`
  }
})
