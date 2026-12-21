// Where the AlphaReign server is. Inside the server (the usual build) that is the page's own
// origin. The web part built on its own (decided for later: "slice the web portion out and bundle
// it on its own") keeps the address it was given here, so nothing else reads window.location.

const KEY = 'alphareign.server'

/** The server's address without a trailing slash; empty for the page's own origin. */
export function serverBase(): string {
  if (import.meta.env?.MODE !== 'standalone') return ''
  return (localStorage.getItem(KEY) ?? '').replace(/\/+$/, '')
}

export function setServerBase(address: string) {
  localStorage.setItem(KEY, address.trim().replace(/\/+$/, ''))
}

/** A path on the server (such as /stream/…/master.m3u8) as a full address. */
export function serverUrl(path: string): string {
  return `${serverBase()}${path}`
}

/** True only for http:// and https:// addresses, blocking javascript: and data: links. */
export function isSafeHttpUrl(address: string | null | undefined): address is string {
  if (!address) return false
  try {
    const parsed = new URL(address)
    return parsed.protocol === 'http:' || parsed.protocol === 'https:'
  } catch {
    return false
  }
}
