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
/** The server's first message, with its version: a tab that joins later gets it too. */
let hello: string | null = null

function open() {
  source = new EventSource('/api/v1/events')
  source.onmessage = (message) => {
    if (typeof message.data === 'string' && message.data.includes('"type":"hello"')) hello = message.data
    for (const port of ports) port.postMessage(message.data)
  }
}

function join(port: MessagePort) {
  ports.add(port)
  if (hello !== null) port.postMessage(hello)
  if (source === null || source.readyState === EventSource.CLOSED) open()
}

;(self as unknown as { onconnect: (event: ConnectEvent) => void }).onconnect = (event) => {
  const port = event.ports[0]
  port.onmessage = (message) => {
    // A tab that is closed or put away says "leave"; one that comes back says "join". When no
    // tab is left the stream is closed too.
    if (message.data === 'join') join(port)
    if (message.data === 'leave') {
      ports.delete(port)
      if (ports.size === 0) {
        source?.close()
        source = null
      }
    }
  }
  port.start()
  join(port)
}
