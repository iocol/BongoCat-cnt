import type { Language } from '@/runtime/protocol'

import enUS from '@/locales/en-US.json'
import ptBR from '@/locales/pt-BR.json'
import viVN from '@/locales/vi-VN.json'
import zhCN from '@/locales/zh-CN.json'
import zhTW from '@/locales/zh-TW.json'

const MESSAGES: Record<Language, unknown> = {
  'zh-CN': zhCN,
  'zh-TW': zhTW,
  'en-US': enUS,
  'pt-BR': ptBR,
  'vi-VN': viVN,
}

function getPath(source: unknown, key: string): string | undefined {
  const value = key.split('.').reduce<unknown>((current, segment) => {
    if (!current || typeof current !== 'object') return undefined
    return (current as Record<string, unknown>)[segment]
  }, source)

  return typeof value === 'string' ? value : undefined
}

export function translate(language: Language, key: string, fallback?: string): string {
  return getPath(MESSAGES[language], key)
    ?? getPath(MESSAGES['en-US'], key)
    ?? fallback
    ?? key
}
