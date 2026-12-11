/** What "Clear" takes off the blocklist: the entries the filters show, or all of them. */
export function clearChoice(kind: 'all' | 'torrent' | 'usenet', reason: string): { protocol?: 'torrent' | 'usenet'; reason?: string; all?: boolean } {
  if (kind === 'all' && reason === '') return { all: true }
  return { protocol: kind === 'all' ? undefined : kind, reason: reason === '' ? undefined : reason }
}
