import type { DeviceDownload } from './api.ts'

const WAITING: Record<string, string> = {
  space: 'Waits for room on the server',
  playback: 'Waits while somebody watches',
  turn: 'Waits for its turn to be prepared',
}

/** What to say about a download of a phone or tablet, and whether "Try again" makes sense. */
export function downloadStatus(d: DeviceDownload, now: number): { text: string; problem: string | null; canRetry: boolean } {
  switch (d.state) {
    case 'failed':
      return { text: 'Could not be prepared', problem: d.error, canRetry: true }
    case 'preparing':
      if (d.retryAt !== null && d.attempts > 0) {
        return { text: `Failed so far, tried again ${inTime(d.retryAt - now)}`, problem: d.error, canRetry: true }
      }
      return { text: WAITING[d.waitingFor ?? ''] ?? 'The server prepares it', problem: null, canRetry: false }
    case 'ready':
      return { text: 'Ready, the device can fetch it', problem: null, canRetry: false }
    case 'downloaded':
      return { text: 'On the device', problem: null, canRetry: false }
    default:
      return { text: 'Waits for the file to be in the library', problem: null, canRetry: false }
  }
}

function inTime(seconds: number): string {
  if (seconds < 90) return 'soon'
  const minutes = Math.round(seconds / 60)
  return minutes < 90 ? `in ${minutes} minutes` : `in ${Math.round(minutes / 60)} hours`
}
