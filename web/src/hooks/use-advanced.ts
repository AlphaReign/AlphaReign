import { useSyncExternalStore } from 'react'

const KEY = 'alphareign.settings.advanced'

function read(): boolean {
  try {
    return localStorage.getItem(KEY) === '1'
  } catch {
    return false
  }
}

// One value for the whole app: every part that asks is told when it changes.
let current = read()
const listeners = new Set<() => void>()

function subscribe(listener: () => void) {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

function toggle() {
  current = !current
  try {
    localStorage.setItem(KEY, current ? '1' : '0')
  } catch {
    // The choice then lasts until the page is closed.
  }
  for (const listener of listeners) listener()
}

/**
 * Whether the less common options show: detailed quality settings, the settings few people
 * change, the list of background jobs. The choice is one for the whole app and is remembered
 * in this browser.
 */
export function useAdvanced(): [boolean, () => void] {
  const advanced = useSyncExternalStore(subscribe, () => current)
  return [advanced, toggle]
}
