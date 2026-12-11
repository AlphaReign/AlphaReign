/** Whether the server says it is another version than the one this page was built for. */
export function isOtherVersion(server: unknown, own: string): server is string {
  return typeof server === 'string' && server.trim() !== '' && own !== 'unknown' && server.trim() !== own.trim()
}

/** The event a page gets when the server it talks to is another version. */
export const NEW_VERSION_EVENT = 'alphareign:new-version'

/** Where the version the server last said it is is kept, for the left menu. */
export const SERVER_VERSION_KEY = ['server-version'] as const

/** How the running server's version reads in the menu: "AlphaReign 0.1.9", or nothing when unknown. */
export function versionLabel(version: unknown): string | null {
  if (typeof version !== 'string') return null
  const plain = version.trim().replace(/^v/, '')
  return plain === '' || plain === 'unknown' ? null : `AlphaReign ${plain}`
}
