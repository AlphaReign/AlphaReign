import { useQuery, useQueryClient } from '@tanstack/react-query'
import { BanIcon, DownloadIcon, FolderInputIcon, Loader2Icon, SearchIcon, Trash2Icon, XIcon } from 'lucide-react'
import { useState } from 'react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { api, type Library, type Retention, type TitleSummary } from '@/lib/api'
import { selectClass } from '@/lib/styles'

/** Whether a title of this kind can be in a library of that kind. */
const fits = (title: TitleSummary, library: Library) =>
  title.kind === 'movie' ? library.kind === 'movie' : title.kind === 'series' ? library.kind === 'series' || library.kind === 'anime' : library.kind === 'music'

const count = (n: number) => `${n} ${n === 1 ? 'title' : 'titles'}`

/**
 * The bar shown while titles are selected on the Library page: what can be done with all of
 * them at once. Each title is done by itself, one after the other, so one that fails does not
 * stop the rest; the message at the end says how many went through and why the first one did not.
 */
export function LibraryBulkBar({
  selected,
  libraries,
  isAdmin,
  onClear,
}: {
  selected: TitleSummary[]
  libraries: Library[]
  isAdmin: boolean
  onClear: () => void
}) {
  const queryClient = useQueryClient()
  const [progress, setProgress] = useState<{ label: string; done: number; total: number } | null>(null)
  const busy = progress !== null

  /** Do `work` for each of `titles`, then say what happened. `done` is the word for the message: "Requested". */
  async function run(label: string, done: string, titles: TitleSummary[], work: (title: TitleSummary) => Promise<unknown>, clear = true) {
    if (titles.length === 0) {
      toast.info('None of the selected titles can take that.')
      return
    }
    let ok = 0
    const failed: string[] = []
    setProgress({ label, done: 0, total: titles.length })
    for (const [index, title] of titles.entries()) {
      try {
        await work(title)
        ok += 1
      } catch (error) {
        failed.push(`${title.name}: ${error instanceof Error ? error.message : 'it failed'}`)
      }
      setProgress({ label, done: index + 1, total: titles.length })
    }
    setProgress(null)
    for (const key of ['titles', 'libraries', 'home', 'requests']) void queryClient.invalidateQueries({ queryKey: [key] })
    const skipped = selected.length - titles.length
    const more = [failed.length > 0 && `${failed.length} failed`, skipped > 0 && `${skipped} left out`].filter(Boolean).join(', ')
    if (failed.length === 0) {
      toast.success(`${done} ${count(ok)}${more ? ` (${more})` : ''}.`)
    } else {
      toast.error(`${done} ${count(ok)} (${more}). The first: ${failed[0]}`, { duration: 12_000 })
    }
    if (clear && failed.length === 0) onClear()
  }

  // Albums are asked for one by one on the artist's page, so an artist is left out of a request.
  const requestable = selected.filter((title) => title.kind !== 'artist')
  const profiles = useQuery({ queryKey: ['quality-profiles'], queryFn: api.qualityProfiles, staleTime: 60_000, enabled: isAdmin }).data?.qualityProfiles ?? []
  const targets = libraries.filter((library) => selected.some((title) => fits(title, library) && title.libraryId !== library.id))
  const n = selected.length

  return (
    <div className="pointer-events-none fixed inset-x-0 bottom-4 z-40 flex justify-center px-4">
      <div
        role="toolbar"
        aria-label="What to do with the selected titles"
        className="pointer-events-auto flex max-w-full flex-wrap items-center gap-2 rounded-2xl border border-border/70 bg-card/95 p-2 pl-4 shadow-2xl shadow-black/30 backdrop-blur-xl"
      >
        <span className="flex items-center gap-2 text-sm font-medium" aria-live="polite">
          {busy && <Loader2Icon className="size-4 animate-spin" />}
          {busy ? `${progress.label} ${progress.done} of ${progress.total}…` : `${count(n)} selected`}
        </span>
        <Button size="sm" disabled={busy} onClick={() => void run('Requesting', 'Requested', requestable, (title) => api.createRequest({ titleId: title.id }))}>
          <DownloadIcon /> Request
        </Button>
        <Button
          size="sm"
          variant="outline"
          disabled={busy}
          title={isAdmin ? 'Take back every request on the selected titles. Files that are there stay.' : 'Take back your request on the selected titles.'}
          onClick={() => {
            const what = isAdmin ? 'every request' : 'your request'
            if (window.confirm(`Take back ${what} on ${count(requestable.length)}? Nothing more is searched for them; files that are there stay.`)) {
              void run('Removing requests', 'Removed the requests on', requestable, (title) => api.cancelTitleRequests(title.id))
            }
          }}
        >
          <BanIcon /> Remove request
        </Button>
        {isAdmin && (
          <>
            <Button
              size="sm"
              variant="outline"
              disabled={busy}
              title="Search the indexers now for what is wanted and has no file"
              onClick={() => void run('Searching', 'Started the search for', selected, (title) => api.searchTitle(title.id, {}), false)}
            >
              <SearchIcon /> Search now
            </Button>
            <select
              aria-label="Keep or remove the files of the selected titles"
              className={`${selectClass} h-8 w-44`}
              disabled={busy}
              value=""
              onChange={(e) => {
                const value = e.target.value as Retention | 'library'
                const retention = value === 'library' ? null : value
                void run('Changing', 'Changed', selected, (title) => api.setTitleRetention(title.id, retention), false)
              }}
            >
              <option value="" disabled>
                Files…
              </option>
              <option value="keep">Keep files</option>
              <option value="jit">Just-in-time</option>
              <option value="library">As the library says</option>
            </select>
            {profiles.length > 0 && (
              <select
                aria-label="Quality profile of the selected titles"
                className={`${selectClass} h-8 w-44`}
                disabled={busy}
                value=""
                onChange={(e) => {
                  const id = e.target.value === 'library' ? null : Number(e.target.value)
                  const titles = selected.filter((title) => title.kind !== 'artist')
                  void run('Changing', 'Changed the quality of', titles, (title) => api.setTitleQualityProfile(title.id, id), false)
                }}
              >
                <option value="" disabled>
                  Quality profile…
                </option>
                <option value="library">As the library</option>
                {profiles.map((profile) => (
                  <option key={profile.id} value={profile.id}>
                    {profile.name}
                  </option>
                ))}
              </select>
            )}
            {targets.length > 0 && (
              <select
                aria-label="Move the selected titles to another library"
                className={`${selectClass} h-8 w-44`}
                disabled={busy}
                value=""
                onChange={(e) => {
                  const library = libraries.find((one) => one.id === Number(e.target.value))
                  if (!library) return
                  const movable = selected.filter((title) => fits(title, library) && title.libraryId !== library.id)
                  if (window.confirm(`Move ${count(movable.length)} and their files to ${library.name}?`)) {
                    void run('Moving', `Moved to ${library.name}:`, movable, (title) => api.moveTitle(title.id, library.id))
                  }
                }}
              >
                <option value="" disabled>
                  Move to…
                </option>
                {targets.map((library) => (
                  <option key={library.id} value={library.id}>
                    {library.name}
                  </option>
                ))}
              </select>
            )}
            <Button
              size="sm"
              variant="outline"
              disabled={busy}
              onClick={() => {
                if (window.confirm(`Delete the files of ${count(n)}? The titles stay in the library, and nothing is searched for again.`)) {
                  void run('Deleting files', 'Deleted the files of', selected, (title) => api.deleteTitleFiles(title.id, { searchAgain: false, block: false }))
                }
              }}
            >
              <FolderInputIcon className="rotate-180" /> Delete files
            </Button>
            <Button
              size="sm"
              variant="destructive"
              disabled={busy}
              onClick={() => {
                if (window.confirm(`Remove ${count(n)} from AlphaReign? Their files are deleted from disk, and their requests and history go too.`)) {
                  void run('Removing', 'Removed', selected, (title) => api.removeTitle(title.id))
                }
              }}
            >
              <Trash2Icon /> Remove
            </Button>
          </>
        )}
        <Button size="icon-sm" variant="ghost" aria-label="Clear the selection" disabled={busy} onClick={onClear}>
          <XIcon />
        </Button>
      </div>
    </div>
  )
}
