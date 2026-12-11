/** Whether the server says it is another version than the one this page was built for. */
export function isOtherVersion(server: unknown, own: string): server is string {
  return typeof server === 'string' && server.trim() !== '' && own !== 'unknown' && server.trim() !== own.trim()
}

/** The event a page gets when the server it talks to is another version. */
export const NEW_VERSION_EVENT = 'alphareign:new-version'
