import { useQuery } from '@tanstack/react-query'

import { api } from '@/lib/api'
import { humanize } from '@/lib/format'

/** What each background job does, in plain words. */
const JOB_LABEL: Record<string, string> = {
  search_item: 'Searching the indexers for a release',
  download: 'Downloading a release',
  torrent_download: 'Downloading a torrent',
  anidb_identify: 'Asking AniDB about anime files',
  definitions_update: 'Fetching the newest torrent site definitions',
  subtitle_search: 'Looking for subtitles',
  subtitle_retry: 'Looking again for subtitles that were not there yet',
  library_scan: 'Looking through a library folder for files',
  notify: 'Sending a notification',
  torrent_seeding: 'Checking which torrents have seeded enough',
  import_download: 'Moving a finished download into the library',
  cancel_download: 'Stopping a download',
  watch_sync: 'Reading what was watched from Plex and Jellyfin',
  library_changed: 'Telling Plex and Jellyfin to rescan',
  lifecycle_sweep: 'Checking for watched files to delete',
  check_files: 'Checking that the files are still on disk',
  poll_feeds: 'Reading the newest releases of the indexers',
  refresh_series: 'Updating a series from TMDB',
  night_search: 'Looking for what is missing and what could be better',
  prove_replacement: 'Reading a new file to its end before it replaces another',
  upgrade_search: 'Looking for better releases of kept files',
  housekeeping: 'Tidying old records',
  convert_item: 'Converting a library video file',
  fill_qualities: 'Reading the quality of library files',
  read_facts: 'Indexing video streams for playback',
}

export function jobLabel(kind: string): string {
  return JOB_LABEL[kind] ?? humanize(kind)
}

/** The number of downloads in progress, for the badge in the side bar. */
export function useActiveDownloadCount(enabled: boolean): number {
  const summary = useQuery({ queryKey: ['downloads', 'summary'], queryFn: api.downloadsSummary, enabled })
  return Object.values(summary.data?.summary.steps ?? {}).reduce((sum, n) => sum + (n ?? 0), 0)
}
