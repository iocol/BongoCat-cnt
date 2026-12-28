import type { ExpressionInfo, MotionInfo } from 'easy-live2d'

import { isMac } from '@/utils/platform'

const DIGIT_KEYS = '1234567890'.split('')
const LETTER_KEYS = Array.from(
  { length: 26 },
  (_, index) => String.fromCharCode(65 + index),
)

function behaviorShortcut(index: number): string {
  const primary = isMac ? 'Command' : 'Control'
  const modifierGroups = [
    [primary],
    [primary, 'Shift'],
    [primary, 'Alt'],
    [primary, 'Shift', 'Alt'],
  ]
  const tiers = [
    ...modifierGroups.map(modifiers => ({ modifiers, keys: DIGIT_KEYS })),
    ...modifierGroups.map(modifiers => ({ modifiers, keys: LETTER_KEYS })),
  ]

  let nextIndex = index

  for (const tier of tiers) {
    if (nextIndex < tier.keys.length) {
      return [...tier.modifiers, tier.keys[nextIndex]].join('+')
    }

    nextIndex -= tier.keys.length
  }

  return ''
}

export function ensureModelShortcuts(
  shortcuts: Record<string, string>,
  modelId: string,
  motions: Array<[string, MotionInfo[]]>,
  expressions: ExpressionInfo[],
): boolean {
  let changed = false
  const behaviorIds: string[] = []

  for (const [groupName, items] of motions) {
    for (const [index] of items.entries()) {
      behaviorIds.push(`${modelId}:motion:${groupName}:${index}`)
    }
  }

  for (const [index] of expressions.entries()) {
    behaviorIds.push(`${modelId}:expression:${index}`)
  }

  for (const [index, id] of behaviorIds.entries()) {
    if (shortcuts[id]) continue

    const shortcut = behaviorShortcut(index)
    if (!shortcut) continue

    shortcuts[id] = shortcut
    changed = true
  }

  return changed
}
