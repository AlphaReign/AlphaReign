// Cross-tab session & profile change notifications and identity transition helpers.

const CHANNEL_NAME = 'alphareign-session'
const TAB_ID = Math.random().toString(36).slice(2)

export function sessionIdentity(user: { id: number; child?: boolean } | null | undefined): string | null {
  return user ? `${user.id}:${Boolean(user.child)}` : null
}

/** True when a previously signed-in identity changed to another user/profile or signed out. */
export function shouldPurgeSessionCache(previous: string | null, current: string | null): boolean {
  return previous !== null && previous !== current
}

/** Notify sibling tabs that the active account or profile changed. */
export function broadcastSessionChange() {
  if (typeof BroadcastChannel === 'undefined') return
  try {
    const channel = new BroadcastChannel(CHANNEL_NAME)
    channel.postMessage({ type: 'changed', from: TAB_ID })
    channel.close()
  } catch {
    // Ignore when BroadcastChannel is unavailable in this browsing context.
  }
}

/** Listen for account or profile changes broadcast from sibling tabs. */
export function subscribeSessionChange(onChange: () => void): () => void {
  if (typeof BroadcastChannel === 'undefined') return () => {}
  let channel: BroadcastChannel
  try {
    channel = new BroadcastChannel(CHANNEL_NAME)
  } catch {
    return () => {}
  }
  channel.onmessage = (event: MessageEvent<{ from?: string } | undefined>) => {
    if (event.data?.from === TAB_ID) return
    onChange()
  }
  return () => channel.close()
}
