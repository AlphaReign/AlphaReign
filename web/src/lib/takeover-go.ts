import type { AppInTheWay, GoTitleState, ListTitle, TakeoverDone, TakeoverGo, TakeoverPlayer } from './api.ts'

const count = (many: number, one: string) => `${many.toLocaleString()} ${many === 1 ? one : `${one}s`}`

const of = (go: Pick<TakeoverGo, 'titles'>, ...states: GoTitleState[]) => states.reduce((sum, state) => sum + (go.titles[state] ?? 0), 0)

/** What a title of a Go is called in each state. Those that need somebody stand first. */
export const TITLE_STATES: { state: GoTitleState; name: string }[] = [
  { state: 'held', name: 'Held back' },
  { state: 'moving', name: 'Moving' },
  { state: 'moved', name: 'Moving' },
  { state: 'backing', name: 'Taken back' },
  { state: 'undoing', name: 'Being undone' },
  { state: 'waits', name: 'Waiting' },
  { state: 'free', name: 'Moved' },
  { state: 'done', name: 'Taken over' },
  { state: 'undone', name: 'Undone' },
  { state: 'left', name: 'Not begun' },
]

export const stateName = (state: GoTitleState) => TITLE_STATES.find((one) => one.state === state)?.name ?? state

/** Whether something is still being worked at, also after the Go itself was stopped. */
export const isAtWork = (go?: Pick<TakeoverGo, 'state' | 'titles'> | null) =>
  !!go && (go.state === 'going' || (go.state !== 'paused' && of(go, 'moving', 'moved', 'free', 'backing', 'undoing') > 0))

/** How far it is: titles that are through, of all. */
export function progress(go: Pick<TakeoverGo, 'titles'>): { through: number; all: number; percent: number } {
  const all = Object.values(go.titles).reduce((sum, many) => sum + many, 0)
  const through = all - of(go, 'waits', 'moving', 'moved', 'backing', 'undoing')
  return { through, all, percent: all === 0 ? 0 : Math.floor((through / all) * 100) }
}

/** Before a Go for many titles, as long as none was taken over yet: that one title first is the good way. Else nothing. */
export function oneFirst(goes: Pick<TakeoverGo, 'titles'>[], titles: number): string | null {
  if (titles < 2 || goes.some((go) => of(go, 'free', 'done') > 0)) return null
  return 'It is best to try a single title first: open one in the list above and press Go there.'
}

/** What the button for the Go says. Nothing is said of a number before it is known. */
export function goButton(check: { titles?: number; failed: boolean }): string {
  if (check.titles === undefined) return check.failed ? 'Go' : 'Looking at what there is to do'
  return `Go for ${count(check.titles, 'title')}`
}

/** Why the Go is not offered for a title of a list. Nothing when it is. */
export function cannotGoText(title: Pick<ListTitle, 'now'>): string | null {
  if (title.now === 'undone') return 'It was undone since this list was made. Make the list again, look at it, and press Go.'
  return title.now === 'over' ? 'It is taken over.' : null
}

/** How a Go stands, in one sentence. */
export function goText(go: TakeoverGo): string {
  const { through, all } = progress(go)
  const undoing = of(go, 'undoing')
  if (undoing > 0) return `${count(undoing, 'title')} ${undoing === 1 ? 'gets its' : 'get their'} old names back.`
  if (go.state === 'going' && go.why) return go.why
  if (go.state === 'going') {
    return through < all
      ? `${through.toLocaleString()} of ${count(all, 'title')} moved${go.step ? `, now ${go.step}` : ''}.`
      : `All files have their names. Now what is missing is asked for${go.step ? `: ${go.step}` : ''}.`
  }
  if (go.state === 'paused') return `Paused after ${through.toLocaleString()} of ${count(all, 'title')}. ${go.why ?? 'It waits for you.'}`
  const over = of(go, 'done', 'free')
  const parts = [
    `${count(over, 'title')} taken over`,
    of(go, 'held') > 0 && `${of(go, 'held').toLocaleString()} held back`,
    of(go, 'undone') > 0 && `${of(go, 'undone').toLocaleString()} undone`,
    of(go, 'left') > 0 && `${of(go, 'left').toLocaleString()} not begun`,
  ].filter(Boolean)
  const why = go.state === 'stopped' ? ` It was stopped${go.why ? `: ${go.why}` : '.'}` : ''
  return `${parts.join(', ')}.${why}`
}

/** How to tell an old app to look after nothing any more, without deleting a file. The words are those of its own page. */
export function howToLetGo(kind: string): string[] {
  const place = kind === 'sonarr' ? 'Series, then Select Series' : 'Movies, then Edit Movies'
  return [
    `Open ${place}, and choose these titles, or all with Select All.`,
    'Press Edit at the bottom, set Monitored to Unmonitored, and apply it. Nothing else is changed by that.',
    'Or switch the whole program off. Then it does not answer, and you say so here.',
    'Do not press Delete there: it offers to delete the files too.',
  ]
}

/** Why an old app is in the way. */
export function inTheWayText(app: AppInTheWay): string {
  const titles = count(app.titles, 'title')
  if (!app.answers) return `${app.name} does not answer. It had ${titles} of these. Is it switched off?`
  const more = app.titles - app.some.length
  return `${app.name} still looks after ${titles}: ${app.some.join(', ')}${more > 0 ? ` and ${more.toLocaleString()} more` : ''}. Two apps would change the same files.`
}

/** The apps of a refusal that somebody can say are off, and those that have to let go first. */
export const mustLetGo = (apps: AppInTheWay[], off: number[]) => apps.filter((app) => app.answers || !off.includes(app.sourceId))

/** Which folder a library of Plex or Jellyfin must have. */
export function folderText(player: Pick<TakeoverPlayer, 'name'>, folder: TakeoverPlayer['folders'][number]): string {
  if (folder.fits) return `${folder.theirs} reads ${folder.reads.join(' and ')}. That is right: the files stay in the folder ${folder.folder}.`
  if (folder.theirs === null) return `No library there has the folder ${folder.folder}. Who wants to play it in ${player.name} adds that folder to a library.`
  return `${folder.theirs} reads ${folder.reads.join(' and ') || 'no folder'}. Add the folder ${folder.folder} to it, as ${player.name} sees it. Else it does not find what moves there.`
}

/** What somebody says with the button at something that could not come in. It names how many, as they are then left to themselves. */
export function mayStayText(left: Pick<TakeoverDone['left'][number], 'kind' | 'many'>): string {
  if (left.kind === 'unseen')
    return left.many === 1 ? 'It may stay outside the media folder' : `All ${left.many.toLocaleString()} may stay outside the media folder`
  if (left.kind === 'files') return left.many === 1 ? 'It may stay as it is' : `All ${left.many.toLocaleString()} may stay as they are`
  return 'It may stay so'
}

/** What the report says about the files, planned beside done. What is looked for can stay open for good. */
export const REPORT_ROWS: Record<TakeoverDoneWhat, { name: string; open: string }> = {
  moved: { name: 'Moved to another folder', open: 'held back or undone' },
  renamed: { name: 'Renamed', open: 'held back or undone' },
  deleted: { name: 'Deleted, as chosen', open: 'go when they were watched, or wait for their delay' },
  converted: { name: 'Converted', open: 'still to come, a few at a time' },
  better: { name: 'Found in better quality', open: 'still looked for' },
  fetched: { name: 'Fetched', open: 'still looked for' },
  stays: { name: 'Left as they are', open: 'held back or undone' },
}
type TakeoverDoneWhat = NonNullable<TakeoverDone['report']>['files'][number]['what']

export const openText = (row: { what: TakeoverDoneWhat; planned: number; done: number }) =>
  row.done < row.planned ? `${(row.planned - row.done).toLocaleString()} ${REPORT_ROWS[row.what].open}` : ''
