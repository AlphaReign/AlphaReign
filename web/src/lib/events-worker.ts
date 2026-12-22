// One event stream for every AlphaReign tab of this browser.
//
// Over plain http a browser opens at most six connections to one server, for all its tabs
// together, and an event stream holds one for as long as it is open. Six tabs with a stream each
// left no connection for anything else: the seventh tab did not load, and no click got an answer.
// This shared worker keeps the one stream and passes each message to every tab.

interface ConnectEvent {
  ports: readonly MessagePort[]
}

const ports = new Set<MessagePort>()
let source: EventSource | null = null
let serverOrigin = ''
let hello: string | null = null
let retryTimer: ReturnType<typeof setTimeout> | null = null
let backoffMs = 2000
let opened = false

function clearRetry() {
  if (retryTimer !== null) {
    clearTimeout(retryTimer)
    retryTimer = null
  }
}

function open() {
  clearRetry()
  source?.close()
  source = new EventSource(`${serverOrigin}/api/v1/events`)
  source.onopen = () => {
    backoffMs = 2000
    // What changed while there was no stream was missed.
    if (opened) for (const port of ports) port.postMessage('{"type":"resync"}')
    opened = true
  }
  source.onmessage = (message) => {
    if (typeof message.data === 'string' && message.data.includes('"type":"hello"')) hello = message.data
    for (const port of ports) port.postMessage(message.data)
  }
  source.onerror = () => {
    if (source && source.readyState === EventSource.CLOSED) {
      source.close()
      source = null
      if (ports.size > 0) {
        const wait = backoffMs
        backoffMs = Math.min(backoffMs * 2, 30_000)
        retryTimer = setTimeout(() => {
          if (ports.size > 0 && (source === null || source.readyState === EventSource.CLOSED)) open()
        }, wait)
      }
    }
  }
}

function join(port: MessagePort, base?: string) {
  if (typeof base === 'string' && base !== serverOrigin) {
    serverOrigin = base
    if (source !== null) {
      source.close()
      source = null
    }
  }
  ports.add(port)
  if (hello !== null) port.postMessage(hello)
  if (source === null || source.readyState === EventSource.CLOSED) open()
}

;(self as unknown as { onconnect: (event: ConnectEvent) => void }).onconnect = (event) => {
  const port = event.ports[0]
  port.onmessage = (message) => {
    const payload = message.data as string | { type?: string; base?: string }
    const kind = typeof payload === 'string' ? payload : payload?.type
    const base = typeof payload === 'object' ? payload?.base : undefined
    if (kind === 'join') join(port, base)
    if (kind === 'leave') {
      ports.delete(port)
      if (ports.size === 0) {
        clearRetry()
        source?.close()
        source = null
      }
    }
  }
  port.start()
}
