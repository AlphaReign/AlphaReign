import { useSyncExternalStore } from 'react'
import { COLOR_SCHEMES, type ColorScheme } from '@/lib/color-schemes'

// The colour scheme belongs to the person: it is saved on their account. This browser also
// remembers the last one, so the page has the right colours before the account is read.
// The name was changed once, so that browsers which had only stored the old default take the new one.
const KEY = 'alphareign.color-scheme.2'
const DEFAULT: ColorScheme = 'zinc'
const listeners = new Set<() => void>()

export function isColorScheme(value: unknown): value is ColorScheme {
  return COLOR_SCHEMES.some((scheme) => scheme.name === value)
}

function remembered(): ColorScheme {
  try {
    const saved = localStorage.getItem(KEY)
    if (isColorScheme(saved)) return saved
  } catch {
    // No storage: the default is used.
  }
  return DEFAULT
}

/** Put a colour scheme on the page and remember it in this browser. With no argument, the remembered one. */
export function applyColorScheme(scheme?: ColorScheme) {
  document.documentElement.dataset.color = scheme ?? remembered()
  // Only a scheme that was chosen is remembered. The default is not, so that it can change.
  if (scheme) {
    try {
      localStorage.setItem(KEY, scheme)
    } catch {
      // The choice then lasts until the page is closed.
    }
  }
  for (const listener of listeners) listener()
}

/** Return to the default colour scheme and clear any remembered browser choice. */
export function resetColorScheme() {
  document.documentElement.dataset.color = DEFAULT
  try {
    localStorage.removeItem(KEY)
  } catch {
    // No storage to clear.
  }
  for (const listener of listeners) listener()
}

/** The colour scheme in use. */
export function useColorScheme(): ColorScheme {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
    () => (document.documentElement.dataset.color as ColorScheme | undefined) ?? DEFAULT,
  )
}
