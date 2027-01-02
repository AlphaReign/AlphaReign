// Typed client for the AlphaReign API. Every error has the shape {error: {code, message}}.

import { serverBase } from './server'
import type { WatchView } from './library-view'
import type { Previews } from './player-bar'
import type { Mark, SkipChoices } from './skipping'

export class ApiError extends Error {
  status: number
  code: string
  constructor(status: number, code: string, message: string) {
    super(message)
    this.status = status
    this.code = code
  }
}

async function request<T>(method: string, path: string, body?: unknown): Promise<T> {
  const response = await fetch(`${serverBase()}/api/v1${path}`, {
    method,
    credentials: 'same-origin',
    // A picture goes as it is, with its own type.
    headers: body === undefined || body instanceof Blob ? undefined : { 'content-type': 'application/json' },
    body: body === undefined ? undefined : body instanceof Blob ? body : JSON.stringify(body),
  })
  const text = await response.text()
  let data: unknown = null
  try {
    data = text ? JSON.parse(text) : null
  } catch {
    data = null
  }
  if (!response.ok) {
    const error = (data as { error?: { code?: string; message?: string } } | null)?.error
    throw new ApiError(response.status, error?.code ?? 'unknown', error?.message ?? `The server answered ${response.status}.`)
  }
  return data as T
}

export interface User {
  id: number
  username: string
  displayName: string | null
  role: 'admin' | 'user'
  avatar: PersonPicture | null
  /** Set from the answer's `profile`: this is a child's profile, not the account itself. */
  child?: boolean
}

/** A choice on "Who's watching?". The limits come only outside a child's profile. */
export interface ViewerProfile {
  id: number
  name: string
  avatar: PersonPicture | null
  child: boolean
  locked: boolean
  current: boolean
  maxAge?: number | null
  showUnrated?: boolean
  libraries?: number[] | null
}

export interface ProfileList {
  profiles: ViewerProfile[]
  leavePinNeeded: boolean
  pinSet: boolean
}

export interface ProfileInput {
  name: string
  maxAge: number | null
  showUnrated: boolean
  libraries: number[] | null
  avatar: string | null
}

export interface PersonPicture {
  id: string
  url: string
}

export function avatarUrl(avatar: PersonPicture): string {
  return `${serverBase()}${avatar.url}`
}

export interface NotificationTarget {
  id: number
  name: string
  kind: NotifyKind
  host: string
  events: string[]
  enabled: boolean
  lastError: string | null
}

export interface NotificationList {
  notifications: NotificationTarget[]
  events: { key: string; label: string }[]
}

export interface NotificationInput {
  name: string
  kind?: NotificationTarget['kind']
  /** Empty on a change keeps the saved address. */
  url: string
  events: string[]
  enabled: boolean
}

export interface LibraryScan {
  state: 'queued' | 'running' | 'done' | 'failed' | 'cancelled'
  report: { libraryId: number; files: number; known: number; added: number; unmatched: [string, string][] } | null
  error: string | null
  finishedAt: number | null
}

/** A torrent site AlphaReign can search because it has a definition for it. */
export interface SiteDefinition {
  id: string
  name: string
  description: string
  access: 'public' | 'semi-private' | 'private' | string
  language: string
  login: string
  address: string | null
  settings: { name: string; kind: string; label: string; default: string; options: [string, string][] }[]
  /** Why AlphaReign cannot use the site yet, or null. */
  unsupported: string | null
  warning: string | null
}

export interface SiteInput {
  name: string
  definitionId: string
  url: string
  config: Record<string, string>
  /** The saved site this is a change of. Its secrets stand in for the ones left empty. */
  indexerId?: number
}

export interface SignInProvider {
  id: number
  kind: 'plex' | 'jellyfin'
  name: string
}

/** A user account as the admin sees it. */
export interface Account {
  id: number
  username: string
  displayName: string | null
  avatar: PersonPicture | null
  role: 'admin' | 'user'
  disabled: boolean
  titleLimit: number | null
  createdAt: number
  lastSeenAt: number | null
  hasPassword: boolean
  activeTitles: number
  linkedAccounts: string | null
  /** Sees every library (the default); otherwise only those in `libraries`. */
  allLibraries: boolean
  libraries: number[]
  /** Libraries left out of "All libraries" and the home for this user. */
  hiddenLibraries: number[]
  /** Most Mb/s outside the home: null follows the setting, 0 is no limit. */
  remoteMaxMbps: number | null
}

export interface Preferences {
  theme?: 'light' | 'dark' | 'system'
  colorScheme?: string
  /** Discover shows titles already in a library in its lists. Left out means no. */
  discoverShowOwned?: boolean
  /** The page that opens first: watch (what to watch) or server (requests and what the server does). */
  home?: 'watch' | 'server'
  /** The library chosen on Home and the Library page (absent: all libraries). Kept for the person. */
  library?: number
  /** Whether each part of an episode is skipped; a part left out: ask. */
  skip?: SkipChoices
  /** Sort and filters of each library, by its id or `all`. Null, only when saving: forget them. */
  libraryViews?: Record<string, WatchView | null>
  /** Subtitles and sound: remembered for each show, and the ones for shows never chosen for. */
  tracks?: TrackSettings
  /** Their own order of the libraries (ids); absent: the server's order. */
  libraryOrder?: number[]
}

export type SubtitleKind = 'full' | 'forced' | 'hearing_impaired'
export type AudioKind = 'main' | 'commentary' | 'described'

/** What somebody wants of a track; `title` only decides between two that are alike. */
export interface TrackWanted {
  language: string | null
  kind?: SubtitleKind | AudioKind
  title?: string | null
}

export interface TrackSettings {
  /** Left out: on. */
  remember?: boolean
  /** Null, only when saving: forget it. */
  subtitle?: TrackWanted | 'off' | null
  audio?: TrackWanted | null
}

export interface SetupStatus {
  needsSetup: boolean
  instanceName: string
  version: string
}

export interface SystemStatus {
  version: string
  commit: string
  uptimeSeconds: number
  dataDir: string
  mediaDir: string
  mediaDirFixed: boolean
  databaseBytes: number
  schemaVersion: number
  diskFreeBytes: number | null
  diskTotalBytes: number | null
  os: string
  arch: string
}

export type SettingValue = boolean | number | string

export interface FolderList {
  path: string
  parent: string | null
  folders: { name: string; path: string }[]
  freeBytes: number | null
  /** False when the folder asked for is not there yet and one above it is listed. */
  exists?: boolean
}

export interface Setting {
  key: string
  kind: 'bool' | 'int' | 'text' | 'secret'
  group: string
  label: string
  /** Shown only when “Show advanced” is on. */
  advanced: boolean
  /** The environment variable that sets it where AlphaReign was started. It cannot be changed in the app then. */
  fixedBy: string | null
  help: string
  min: number | null
  max: number | null
  default: SettingValue
  value: SettingValue
  /** How a value is written, where the kind alone does not say it. */
  format: 'hour' | 'port' | 'path' | 'address' | 'list' | 'lines' | null
  /** The values it may have. With the format `list` it may have several. */
  choices: { value: string; label: string }[] | null
  /** It applies only after AlphaReign is started again. */
  restart: boolean
  /** What else there is to say about it now, such as the folder in use. */
  note: string | null
  /** It is not set but made by this route. */
  action: SettingAction | null
}

export interface SettingAction {
  label: string
  method: string
  path: string
}

/** A page of the settings with the groups of settings on it, in order. */
export interface SettingSection {
  id: string
  name: string
  groups: { name: string; help: string | null; test: SettingAction | null }[]
}

export interface Settings {
  settings: Setting[]
  sections: SettingSection[]
}

export interface Job {
  id: number
  kind: string
  state: 'queued' | 'running' | 'done' | 'failed' | 'cancelled'
  priority: number
  attempts: number
  maxAttempts: number
  runAt: number
  startedAt: number | null
  finishedAt: number | null
  error: string | null
  createdAt: number
}

export interface Schedule {
  kind: string
  intervalSecs: number
  lastRunAt: number | null
  nextRunAt: number
}

export type ItemState = 'not_on_disk' | 'wanted' | 'downloading' | 'on_disk' | 'watched' | 'deleted' | 'unavailable'

export interface QualityProfile {
  id: number
  name: string
  qualities: string[]
  cutoff: string | null
  upgradesAllowed: boolean
  minFormatScore: number
  formatScores: Record<string, number>
  libraryCount: number
  /** How many titles use it as their own profile. */
  titleCount: number
  builtIn: boolean
}

export interface QualityProfileInput {
  name: string
  qualities: string[]
  cutoff: string | null
  upgradesAllowed: boolean
  minFormatScore: number
  formatScores: Record<string, number>
}

export type ConditionKind = 'release_title' | 'release_group' | 'source' | 'resolution' | 'size'

export interface FormatCondition {
  kind: ConditionKind
  value: string
  minGb: number | null
  maxGb: number | null
  negate: boolean
  required: boolean
}

export interface CustomFormat {
  id: number
  name: string
  conditions: FormatCondition[]
}

export interface NameExplanation {
  quality: string
  movie: {
    title: string
    year: number | null
    releaseGroup: string | null
    videoCodec: string | null
  } | null
  episode: {
    season: number
    episodes: number[]
    fullSeason: boolean
    release: { title: string; releaseGroup: string | null }
  } | null
  formats: string[]
}

export type LibraryKind = 'movie' | 'series' | 'anime' | 'music'
export type Retention = 'keep' | 'jit'

export interface Library {
  id: number
  name: string
  /** For the person asking: part of "All libraries" and the home (false: only opens on its own). */
  shownInAll?: boolean
  kind: LibraryKind
  folder: string
  retention: Retention
  keepAhead: number | null
  qualityProfileId: number
  titleCount: number
  /** Where a request goes that names no library. One library of each kind has this. */
  isDefault: boolean
  /** What the library prefers in a release, best first: release groups, words, languages. */
  preferences: string[]
  /** What a release must have to be taken at all. */
  required: string[]
  /** Words a release must not have. */
  forbidden: string[]
  /** Later episodes are taken from the release group the season started with. */
  sameGroup: boolean
  /** Episodes go in "Season 01" folders. */
  seasonFolders: boolean
  /** The indexers the library prefers, by id, best first. */
  indexers: number[]
  /** Search only the indexers in that list. */
  indexersOnly: boolean
  /** Just-in-time works a season at a time. */
  bySeason: boolean
  /** How the library converts the videos that come in. Null leaves them as they are. */
  convert: Conversion | null
  /** The subtitle languages of this library, when it has its own. */
  subtitleLanguages: string | null
  /** The settings only this type of library has. */
  typeSettings: TypeSettings
}

/** Settings of one type of library. Null takes the setting made for the whole app. */
export interface TypeSettings {
  /** Anime: releases with the dub beside the original sound. */
  dualAudio: 'any' | 'prefer' | 'require'
  /** Anime: ask AniDB what the files of this library are. */
  anidb: boolean
  /** Anime: also search by the number counted from the first episode. */
  absoluteNumbers: boolean
  /** Movies: days to wait after a movie comes out. */
  searchAfterDays: number | null
  /** The largest movie, or the largest episode, in GB. 0 is no limit. */
  maxGb: number | null
  /** Music: the kinds of albums to list. */
  albumKinds: string | null
  checkComplete: boolean | null
  writeTags: boolean | null
}

export interface Conversion {
  video: 'keep' | 'h264' | 'h265'
  /** The most lines the picture may have; 0 for no limit. */
  maxHeight: number
  audio: 'keep' | 'aac' | 'ac3'
  container: 'mkv' | 'mp4'
  quality: 'high' | 'medium' | 'small'
}

export type MediaKind = 'movie' | 'series' | 'anime' | 'music'

/** An anime found at AniDB by its name. */
export interface AnidbResult {
  aid: number
  /** The main name, in Latin letters. */
  name: string
  english: string | null
  /** Set when it is in the catalogue already. */
  titleId: number | null
}

export interface SearchResult {
  kind: MediaKind
  /** Set for a movie or a series. */
  tmdbId?: number
  /** Set for an artist: the MusicBrainz id. */
  mbid?: string
  name: string
  year: number | null
  overview: string | null
  posterPath: string | null
  rating: number | null
  titleId: number | null
  state: ItemState | null
  /** In Discover: how it stands with it here. */
  status?: 'in_library' | 'downloading' | 'requested' | 'waiting' | 'none'
}

/** A message for the person who is signed in. */
export interface Notice {
  id: number
  at: number
  kind: 'approved' | 'declined' | 'ready' | 'problem'
  titleId: number | null
  message: string
  read: boolean
}

export type ProblemKind = 'video' | 'audio' | 'subtitles' | 'other'

/** A problem somebody reported with a file. */
export interface Problem {
  id: number
  userId: number
  username: string
  itemId: number
  titleId: number
  itemName: string
  kind: ProblemKind
  note: string
  at: number
  state: 'open' | 'resolved'
  resolution: string | null
}

export type NotifyKind = 'ntfy' | 'discord' | 'telegram' | 'gotify' | 'slack' | 'webhook'

/** A copy of the database in the backups folder. */
export interface Backup {
  name: string
  sizeBytes: number
  at: number
}

/** One page of Discover: a list, or what was found for words. */
export interface DiscoverPage {
  results: SearchResult[]
  /** Null: that was all. Else the next page has at least one title. */
  nextCursor: string | null
  /** Null when it is not known. */
  total: number | null
  /** The filters were applied to the first so many titles only, as TMDB has more. */
  among: number | null
  /** How many titles that are here already were left out of this page. */
  hidden: number
  /** For the recommended list: how many of the person's own titles it was made from. */
  basedOn: number | null
  configured: boolean
}

export interface PersonCredit {
  id: number
  name: string
  role: string | null
  profilePath: string | null
}

/** What a title page shows from TMDB, for a title that need not be in the catalogue. */
export interface DiscoverDetail {
  title: SearchResult
  backdropPath: string | null
  tagline: string | null
  status: string | null
  runtime: number | null
  seasons: number | null
  episodes: number | null
  genres: string[]
  imdbId: string | null
  /** The collection a movie belongs to, such as a trilogy. */
  collection: { id: number; name: string } | null
  cast: PersonCredit[]
  crew: PersonCredit[]
  /** The YouTube id of a trailer. */
  trailer: string | null
  region: string
  providers: { name: string; logoPath: string | null; way: string }[]
  similar: SearchResult[]
}

/** Movies that belong together, such as a trilogy. */
export interface Collection {
  id: number
  name: string
  overview: string | null
  posterPath: string | null
  backdropPath: string | null
  movies: SearchResult[]
}

export interface Person {
  id: number
  name: string
  biography: string | null
  profilePath: string | null
  birthday: string | null
  deathday: string | null
  placeOfBirth: string | null
  knownFor: string | null
  credits: (SearchResult & { role: string | null })[]
}

export interface TitleSummary {
  id: number
  kind: string
  name: string
  year: number | null
  posterPath: string | null
  libraryId: number | null
  state: ItemState | null
  episodesOnDisk: number
  episodeCount: number
}

export interface Item {
  id: number
  kind: string
  seasonNumber: number | null
  episodeNumber: number | null
  name: string | null
  airDate: string | null
  state: ItemState
  stateChangedAt: number
  stateDetail: string | null
  /** For an album: its release group at MusicBrainz. */
  externalId: string | null
  /** The season and number in the ordering releases use, when TMDB lists the series as one long season. */
  altSeason: number | null
  altEpisode: number | null
  /** Why the file on disk cannot be played (it could not be read), or null. */
  unplayable: string | null
}

/** Something this install lacks or that is wrong, with what to do about it. */
export interface HealthProblem {
  level: 'error' | 'warning'
  message: string
  fix: string
  /** The Settings tab where it is fixed, or empty. */
  settingsTab: string
  /** A page of the app where it is fixed, when it is not in Settings. */
  link?: string
}

/** One search of the night. */
export interface Night {
  id: number
  startedAt: number
  finishedAt: number | null
  /** How it ended; null while it goes on. */
  ended: 'done' | 'time' | 'limits' | 'indexers' | null
  planned: number
  looked: number
  found: number
  /** How many were not reached when it was over. */
  notReached: number
  /** How many of its downloads failed. */
  failed: number
  /** How many better files it could bring, and what that followed from; null when it did not come to one. */
  most: number | null
  mostWhy: 'files' | 'room' | 'time' | null
}

/** One thing a night looked for, and what became of it. */
export interface NightItem {
  itemId: number
  titleId: number
  titleName: string
  kind: string
  season: number | null
  episode: number | null
  name: string | null
  why: 'missing' | 'reported' | 'dub' | 'codec' | 'words' | 'quality' | 'group'
  state: 'planned' | 'nothing' | 'skipped' | 'not_reached' | 'coming' | 'here' | 'refused'
  detail: string | null
  release: string | null
  goodEnough: boolean
  /** What was taken for it before in this night and failed; `release` is what came instead. */
  failed: { release: string; why: string }[]
}

export interface NightReport {
  enabled: boolean
  hour: number
  run: number | null
  items: NightItem[]
  nights: Night[]
  /** Replaced files that can be put back, the newest first. */
  kept: KeptFile[]
}

/** A file that was replaced and is still kept. */
export interface KeptFile {
  mediaFileId: number
  itemId: number
  titleId: number
  titleName: string
  kind: string
  season: number | null
  episode: number | null
  name: string | null
  /** The release it came from, and that of the file there now. */
  release: string
  present: string
  sizeBytes: number
  replacedAt: number
  /** It is deleted after this. Null: it stays until the takeover of its library is done, and 30 days more. */
  until: number | null
  goodEnough: boolean
  /** The old file was put back, and this is the newer one: to put it back takes that back. */
  newer: boolean
}

/** A movie, an episode or an album AlphaReign is looking for and does not have. */
export interface MissingItem {
  itemId: number
  kind: string
  season: number | null
  episode: number | null
  name: string | null
  state: ItemState
  detail: string | null
  since: number
  titleId: number
  titleName: string
  posterPath: string | null
}

export interface CalendarEntry {
  /** The day it airs or comes out, as YYYY-MM-DD. */
  date: string
  titleId: number
  titleName: string
  posterPath: string | null
  kind: string
  itemId: number
  season: number | null
  episode: number | null
  episodeName: string | null
  state: ItemState
  /** Someone has an open request for the title. */
  requested: boolean
}

export interface MediaFile {
  id: number
  itemId: number
  path: string
  sizeBytes: number
  quality: string | null
  releaseName: string | null
  addedAt: number
  deletedAt: number | null
  /** The release group as AniDB names it, for anime files AniDB knows. */
  anidbGroup: string | null
  anidbEpisode: string | null
}

export interface TitleDetail {
  id: number
  kind: string
  libraryId: number | null
  name: string
  originalName: string | null
  year: number | null
  overview: string | null
  status: string | null
  runtimeMinutes: number | null
  releaseDate: string | null
  posterPath: string | null
  backdropPath: string | null
  retention: Retention
  /** The title's own choice, when it has one. Null follows the library. */
  ownRetention: Retention | null
  /** The quality profile it is searched by: its own, else its library's. */
  qualityProfileId: number | null
  /** Its own quality profile; null follows the library. */
  ownQualityProfileId: number | null
  externalIds: Record<string, string>
  items: Item[]
  /** What this title prefers in a release, best first. It comes before its library's list. */
  preferences: string[]
  /** What a release of this title must have. */
  required: string[]
  /** Words a release must not have. */
  forbidden: string[]
  files: MediaFile[]
  /** It came with the import from other apps and is left alone: all of it, or only some of its files. */
  handsOff?: 'title' | 'files' | null
}

export interface MediaRequest {
  id: number
  userId: number
  username: string
  titleId: number
  titleName: string
  state: 'pending' | 'active' | 'done' | 'cancelled' | 'declined'
  createdAt: number
  keepAhead: number | null
  /** For a series: the seasons asked for. Null is every season. */
  seasons: number[] | null
  /** For a series: episodes that aired before this day are not asked for. */
  fromDate: string | null
  specials: boolean
  /** For a series: only the episodes in `itemIds`, chosen one by one. */
  onlyItems: boolean
  itemIds: number[]
}

/** What a series request asks for. */
export interface RequestScope {
  seasons: number[] | null
  onlyNew: boolean
  specials: boolean
}

/** A request that waits for an admin. */
export interface PendingRequest {
  id: number
  userId: number
  username: string
  titleId: number
  titleName: string
  year: number | null
  kind: string
  posterPath: string | null
  createdAt: number
  /** Like "S01E04", when it is for some episodes only. */
  episodes: string[] | null
}

export interface HomeEntry {
  requestId: number
  titleId: number
  name: string
  year: number | null
  posterPath: string | null
  state: ItemState
  kind: string
  episodesReady: number
}

/** A title that got a file lately. */
export interface RecentEntry {
  titleId: number
  name: string
  year: number | null
  posterPath: string | null
  kind: string
  addedAt: number
  /** How many movies, episodes or albums of it have a file from the last month. */
  items: number
}

export interface HomeSummary {
  recent: RecentEntry[]
  ready: HomeEntry[]
  arriving: HomeEntry[]
  unavailable: HomeEntry[]
  setup: {
    library: boolean
    metadata: boolean
    indexer: boolean
    usenetServer: boolean
    mediaServer: boolean
  }
  jitEnabled: boolean
}

export interface HistoryEntry {
  id: number
  at: number
  kind: string
  titleId: number | null
  titleName: string | null
  username: string | null
  message: string
}

export interface Indexer {
  id: number
  name: string
  kind: string
  url: string
  hasApiKey: boolean
  enabled: boolean
  priority: number
  failures: number
  disabledUntil: number | null
  lastError: string | null
  /** The most searches a day. Null is no limit. */
  dailyLimit: number | null
  minSeeders: number | null
  seedRatioPercent: number | null
  seedHours: number | null
  callsToday: number
  callsWeek: number
  failedWeek: number
  averageMs: number
}

export type IndexerOptions = Pick<Indexer, 'dailyLimit' | 'minSeeders' | 'seedRatioPercent' | 'seedHours'>

export interface IndexerInput {
  /** `newznab` for Usenet, `torznab` for torrents. Fixed once the indexer is saved. */
  kind?: 'newznab' | 'torznab' | 'nyaa'
  name: string
  url: string
  apiKey: string
  enabled: boolean
  /** For a test of a saved indexer: its saved key is used when `apiKey` is empty. */
  indexerId?: number
}

export interface UsenetServer {
  id: number
  name: string
  host: string
  port: number
  tls: boolean
  username: string
  hasPassword: boolean
  connections: number
  priority: number
  enabled: boolean
}

export interface UsenetServerInput {
  id?: number
  name: string
  host: string
  port: number
  tls: boolean
  username: string
  password: string
  connections: number
  priority: number
  enabled: boolean
}

export interface Download {
  /** A torrent that is in the library and still gives back to other peers. */
  seeding: boolean
  uploadedBytes: number
  id: number
  itemId: number
  titleId: number
  titleName: string
  protocol: string
  name: string
  state: 'queued' | 'downloading' | 'verifying' | 'repairing' | 'unpacking' | 'importing' | 'imported' | 'failed' | 'cancelled' | 'paused'
  totalBytes: number
  doneBytes: number
  error: string | null
  createdAt: number
  startedAt: number | null
  finishedAt: number | null
  speed: number | null
}

/** The download line as a whole, over every download and not only the ones a list shows. */
export interface QueueSummary {
  /** How many are at each step that is not over: queued, downloading, verifying, repairing, unpacking, importing, paused. */
  steps: Partial<Record<Download['state'], number>>
  waiting: number
  waitingBytes: number
  usenetWaitingBytes: number
  /** The pace of the last Usenet downloads, from start to imported. */
  usenetBytesASecond: number | null
  /** A rough time for the Usenet line at that pace. */
  usenetSecondsLeft: number | null
}

export interface Release {
  id: number
  itemId: number
  indexerName: string | null
  title: string
  sizeBytes: number
  publishedAt: number | null
  quality: string | null
  releaseGroup: string | null
  score: number
  rejectedReason: string | null
  /** Why it stands behind others that may be taken too, in a sentence: its codec, or that it is much smaller than the file here. */
  behind: string | null
  /** It is not this episode at all: a wider search found it for another episode. */
  otherEpisode: boolean
  grabbedAt: number | null
  formatScore: number
  formats: string[]
  /** The library's preferences the release matched, best first. */
  preferred: string[]
  /** It holds more than one episode: a season pack, a batch or a double episode. */
  pack: boolean
  protocol: 'usenet' | 'torrent'
  seeders: number | null
  /** The page of the release at the indexer. */
  infoUrl: string | null
  /** A torrent its site does not count against the download ratio. */
  freeleech: boolean
  /** What its name says: the codec of the picture, the languages of its sound (codes), and whether it has the dub. */
  codec: 'h264' | 'h265' | 'av1' | 'older' | null
  languages: string[]
  dub: 'both' | 'only' | null
}

export type MediaServerKind = 'plex' | 'jellyfin'

export interface MediaServer {
  id: number
  kind: MediaServerKind
  name: string
  url: string
  enabled: boolean
  lastError: string | null
  links: { libraryId: number; serverKey: string }[]
  accounts: {
    userId: number
    serverUserId: string
    serverUsername: string | null
  }[]
}

export interface MediaServerInfo {
  name: string
  version: string
  libraries: { key: string; name: string; kind: string }[]
  users: { id: string; name: string }[]
}

export type ImportSourceKind = 'sonarr' | 'radarr' | 'shoko'

/** Requested: what the app looks out for is fetched. Watched: marked as seen, nothing is fetched. */
export type ImportMode = 'requested' | 'watched' | 'added'

export type TakeoverPart = 'library' | 'title' | 'file' | 'mark'

/** How many lines of one part of an import came out one way. */
export interface TakeoverCount {
  part: TakeoverPart
  plan: 'take' | 'here' | 'skip'
  result: 'done' | 'skipped' | null
  /** The library, or the person for watch marks. */
  shown: string
  lines: number
  bytes: number
}

/** One import from Plex, Jellyfin, Sonarr and Radarr, or its preview (docs/takeover.md). */
export interface TakeoverRun {
  id: number
  state: 'previewing' | 'previewed' | 'importing' | 'stopped' | 'done' | 'failed'
  sources: { apps: number[]; servers: number[] }
  createdAt: number
  previewedAt: number | null
  finishedAt: number | null
  /** What is being done right now. */
  step: string | null
  error: string | null
  /** Not in the list of the runs. */
  counts?: TakeoverCount[]
}

export interface TakeoverLine {
  id: number
  part: TakeoverPart
  plan: TakeoverCount['plan']
  label: string
  why: string | null
  shown: string
  result: TakeoverCount['result']
  note: string | null
  size: number | null
  addedAt: number | null
}

export interface TakeoverLineFilter {
  part?: TakeoverPart
  plan?: TakeoverCount['plan']
  /** Only what was to be done and could not be. */
  failed?: boolean
  after?: number
}

export interface TakeoverPage {
  apps: { id: number; kind: ImportSourceKind; name: string }[]
  servers: { id: number; kind: MediaServerKind; name: string; people: string[] }[]
  mediaFolder: string
  /** The newest, with its numbers. */
  run: TakeoverRun | null
  runs: TakeoverRun[]
}

/** What becomes of a file when AlphaReign looks after it. */
export type ListWhat = 'stays' | 'renamed' | 'moved' | 'converted' | 'better' | 'fetched' | 'deleted'
export type RuleSide = 'theirs' | 'ours'

export interface ListSum {
  files: number
  bytes: number
}

/** A rule of an old app beside ours. */
export interface TakeoverRule {
  key: string
  about: string
  name: string
  theirs: string | null
  ours: string | null
  verdict: 'same' | 'differs' | 'absent'
  notes: string[]
  /** Whose rule the list was made with. None when there is nothing to choose. */
  chosen: RuleSide | null
  titles: number
  /** Just-in-time: how many files, and bytes, go at once when ours is chosen. */
  deletes: [number, number] | null
}

export interface ListSummary {
  /** Nothing waits for its takeover: every title, with the rules of today, and no choices. */
  onlyLooking: boolean
  titles: number
  files: ListSum
  counts: Partial<Record<ListWhat, ListSum>>
  /** A guess at how much room what is fetched takes, and how much more the better files. */
  fetchedBytes: number | null
  betterBytes: number | null
  search: { files: number; atNight: boolean; mostFiles: number; mostCalls: number; nights: number | null }
  warnings: string[]
  rules: TakeoverRule[]
  /** The old folders the import made libraries for. */
  folders: OldFolder[]
  /** Files that are written once more, for each disk. */
  copies: ListCopies[]
}

/** An old folder, and the library its files go into. */
export interface OldFolder {
  libraryId: number
  library: string
  folder: string
  kind: string
  titles: number
  files: ListSum
  /** None: they stay in a library of their own. */
  into: number | null
  suggested: number | null
  choices: { id: number; name: string; kind: string }[]
  how: 'renamed' | 'copied' | 'refused' | null
  /** Why it is refused. */
  why: string | null
  /** Titles that stay in the old folder all the same. */
  stay: number
}

export interface ListCopies {
  libraries: string[]
  files: number
  bytes: number
  /** At most at one time. */
  needs: number
  free: number | null
  fits: boolean
}

/** The list of what AlphaReign will do with the files (docs/takeover.md, part 2). */
export interface TakeoverList {
  id: number
  state: 'making' | 'ready' | 'failed'
  choices: Record<string, RuleSide>
  /** What was chosen for the old folders, by the id of their library. */
  into: Record<string, number | null>
  createdAt: number
  finishedAt: number | null
  step: string | null
  error: string | null
  summary: ListSummary | null
}

export interface ListTitle {
  titleId: number
  title: string
  library: string
  /** The library its files go into, when that is another one. */
  into: string | null
  counts: Partial<Record<ListWhat, ListSum>>
  place: number
  /** waits: the Go can be pressed for it with this list; undone: it needs a new list; over: it is taken over. */
  now: 'waits' | 'undone' | 'over'
}

export interface ListFile {
  id: number
  mediaFileId: number | null
  label: string
  what: ListWhat
  rule: string
  why: string
  path: string | null
  becomes: string | null
  bytes: number
}

export interface TakeoverListPage {
  list: TakeoverList | null
  /** The newest, when it is being made or did not get ready. */
  newest: TakeoverList | null
  waits: boolean
  outdated: boolean
}

export type GoTitleState = 'waits' | 'moving' | 'moved' | 'free' | 'done' | 'held' | 'backing' | 'undoing' | 'undone' | 'left'

/** One Go: carries out a list, for everything, a library or a title (docs/takeover.md, part 3). */
export interface TakeoverGo {
  id: number
  listId: number
  /** The library or title it is for. Null: everything. */
  onlyFor: string | null
  state: 'going' | 'paused' | 'stopped' | 'done'
  /** The title it is at. */
  step: string | null
  why: string | null
  /** The old apps it waits for, because they do not answer. Empty when it waits for none. */
  waitsForApps: AppInTheWay[]
  createdAt: number
  finishedAt: number | null
  titles: Partial<Record<GoTitleState, number>>
  renamed: number
}

export interface GoTitle {
  id: number
  titleId: number
  title: string
  state: GoTitleState
  why: string | null
  canUndo: boolean
}

/** An old app that still looks after some of the titles, or does not answer. */
export interface AppInTheWay {
  sourceId: number
  name: string
  kind: string
  answers: boolean
  titles: number
  some: string[]
}

/** What a Go has ahead of it. */
export interface GoAhead {
  titles: number
  deleted: number
  deletedBytes: number
  /** When those files go: not at once. Null when none is deleted. */
  deletedWhen: string | null
  held: number
}

export type GoPressed = { outcome: 'begun'; id: number } | { outcome: 'refused'; apps: AppInTheWay[] }

/** What a Go is for. Neither: everything. */
export interface GoScope {
  libraryId?: number
  titleId?: number
}

export interface TakeoverGoPage {
  goes: TakeoverGo[]
  /** Titles that wait, by library. */
  waiting: { id: number; name: string; titles: number }[]
}

/** Which folders a Plex or Jellyfin must have, so that it finds the files again. */
export interface TakeoverPlayer {
  id: number
  kind: string
  name: string
  error: string | null
  folders: { library: string; folder: string; theirs: string | null; reads: string[]; fits: boolean }[]
}

export interface ListBeside {
  path: string
  /** Null: it stays where it is. */
  becomes: string | null
  bytes: number
}

/** What was planned, beside what was done. */
export interface TakeoverReport {
  begun: number
  pressed: number
  finished: number | null
  titles: number
  states: Partial<Record<GoTitleState, number>>
  files: { what: ListWhat; planned: number; done: number; bytes: number }[]
}

/** Whether the old apps are still needed (docs/takeover.md, part 4). */
export interface TakeoverDone {
  state: 'none' | 'almost' | 'done'
  since: number | null
  left: {
    kind: 'import' | 'going' | 'held' | 'waits' | 'unseen' | 'files' | 'people' | 'apps'
    many: number
    what: string
    todo: string
    some: string[]
    mayStay: boolean
  }[]
  /** Files that stay left alone, as it was chosen. */
  stays: number
  /** Files that just-in-time still deletes, as it was chosen, and when, in words. */
  goesLater: { files: number; bytes: number; says: string } | null
  /** Why files are not converted now, in words: their originals are kept, and there is too little room. */
  waitsForRoom: string | null
  apps: { sourceId: number; name: string; kind: string; needed: boolean; says: string[]; off: string | null }[]
  players: { name: string; kind: string; says: string }[]
  report: TakeoverReport | null
  told: { id: number; at: number; report: TakeoverReport }[]
}

/** A Sonarr, Radarr or Shoko that titles are imported from. The API key is never sent back. */
export interface ImportSource {
  id: number
  kind: ImportSourceKind
  name: string
  url: string
}

export interface ImportSourceInput {
  kind: ImportSourceKind
  name: string
  url: string
  apiKey: string
}

/** What one import did. */
export interface ImportReport {
  source: string
  mode: ImportMode | null
  titles: number
  added: number
  known: number
  requested: number
  watched: number
  files: number
  filesAdded: number
  filesKnown: number
  /** What was not taken, and why. At most 200 are listed. */
  skipped: [string, string][]
  skippedCount: number
  warning?: string
}

export interface ImportRun {
  state: 'queued' | 'running' | 'done' | 'failed' | 'cancelled'
  report: ImportReport | null
  error: string | null
  finishedAt: number | null
}

export interface MediaServerInput {
  kind: MediaServerKind
  name: string
  url: string
  token: string
  enabled: boolean
}

export interface PlexAccountServer {
  id: string
  name: string
  owned: boolean
  connections: { uri: string; local: boolean; relay: boolean }[]
}

export interface SyncReport {
  servers: number
  newlyWatched: number
  noLongerWatched: number
  errors: string[]
}

export interface Blocked {
  id: number
  releaseTitle: string
  reason: string
  /** The reason without its details, to choose entries by. */
  reasonKind: string
  at: number
  /** Until when it is kept off; null is for good. */
  until: number | null
  protocol: 'torrent' | 'usenet' | null
  titleId: number | null
  titleName: string | null
}

/** Which entries to take off the blocklist. Entries must match every part given. */
export interface BlocklistChoice {
  ids?: number[]
  protocol?: 'torrent' | 'usenet'
  reason?: string
  all?: boolean
}

/** Address of a poster or backdrop in AlphaReign's image cache. */
export function imageUrl(path: string | null, size: 'w185' | 'w342' | 'w500' | 'w780' | 'w1280'): string | undefined {
  return path ? `${serverBase()}/api/v1/images/tmdb/${size}${path}` : undefined
}

export interface PlayProfile {
  containers: string[]
  video: { codec: string; bitDepth?: number[]; hdr?: string[]; maxWidth?: number; maxHeight?: number }[]
  audio: { codec: string; maxChannels?: number; atmos?: boolean }[]
  subtitles: { text: string[]; styled: string[]; image: string[] }
  maxBitrate: number
  displayHeight?: number
}

export interface PlayStart {
  itemId: number
  mediaFileId?: number
  audioTrack?: number
  subtitleTrack?: number
  /** The first start of an item: tracks that are not named are those chosen for the show. */
  remembered?: boolean
  start?: number
  quality?: string
  profile: PlayProfile
  /** The session this one takes the place of, because playing it failed. */
  previous?: PlayFailure
}

export interface PlayFailure {
  sessionId: string
  failed: 'open' | 'decode' | 'network' | 'stalled' | 'larger'
  detail?: string
}

export interface StreamPlan {
  action: 'copy' | 'convert' | 'client' | 'burn'
  index: number
  codec: string
  from?: string
  channels?: number
  atmos?: boolean
  height?: number
  bitrate?: number
  toneMap?: boolean
  dolbyVision?: number
}

export interface PlayTrack {
  index: number
  kind: SubtitleKind | AudioKind
  language: string | null
  title: string | null
  codec: string
  channels?: number
  default: boolean
  forced: boolean
  atmos?: boolean
}

export interface PlaySession {
  contract: number
  sessionId: string
  titleId: number
  method: 'direct' | 'remux' | 'transcode'
  reasons: string[]
  video: StreamPlan | null
  audio: StreamPlan | null
  subtitle?: StreamPlan | null
  duration: number
  start: number
  urls: { hls: string | null; file: string | null; subtitle: string | null; fonts?: string[] }
  tracks: { audio: PlayTrack[]; subtitles: PlayTrack[] }
  chapters: { start: number; end: number; title: string | null }[]
  marks: Mark[]
  /** Small pictures for seeking; null while there are none. */
  previews?: Previews | null
  /** What the person wants for each kind of mark. */
  skip: SkipChoices
  /** How the tracks came about; each null when nothing was chosen for the show and there is no default. */
  choice?: { subtitle: { match: string } | null; audio: { match: string } | null; message: string | null } | null
  /** Set when this start takes the place of one that failed. */
  retry: { attempt: number; message: string } | null
  /** The next episode, for Up next. */
  next: { itemId: number; name: string | null; seasonNumber: number | null; episodeNumber: number | null } | null
}

/** An app signed in with a device token. */
export interface Device {
  id: number
  name: string
  createdAt: number
  lastUsedAt: number | null
  username: string
  mine: boolean
  /** The device that asks. In a browser none is. */
  current: boolean
}

/** Something a phone or tablet of this person keeps, or waits for, to watch without the server. */
export interface DeviceDownload {
  id: number
  deviceName: string | null
  titleId: number
  titleName: string
  itemName: string | null
  seasonNumber: number | null
  episodeNumber: number | null
  quality: string
  /** The kept version it is; null for the original. */
  versionName: string | null
  state: 'waiting_for_server' | 'preparing' | 'ready' | 'downloaded' | 'failed'
  sizeBytes: number | null
  /** While it is to be prepared: no room for it, people who watch come first, or another download does. */
  waitingFor: 'space' | 'playback' | 'turn' | null
  /** Why the last try to prepare it failed. */
  error: string | null
  attempts: number
  /** When the next try begins, after one that failed. */
  retryAt: number | null
  updatedAt: number
}

/** One tile of the watch-first home: an item to play (or one still to come), or a title to open. */
export interface HomeTile {
  titleId: number
  titleName: string
  titleKind: 'movie' | 'series' | 'artist'
  year: number | null
  posterPath: string | null
  backdropPath: string | null
  itemId: number | null
  itemName: string | null
  seasonNumber: number | null
  episodeNumber: number | null
  position: number
  duration: number | null
  playable: boolean
  state: 'wanted' | 'downloading' | 'not_on_disk' | 'unavailable' | 'upcoming' | null
  airDate: string | null
  note: string | null
  progress: number | null
}

/** The small pictures shown while seeking: how many films have them, and the space they take. */
export interface PreviewStatus {
  files: number
  done: number
  failed: number
  bytes: number
  libraries: { libraryId: number; on: boolean; files: number; done: number; failed: number; bytes: number }[]
  waitsFor: 'playback' | 'download' | 'space' | 'night' | null
}

export interface HomeRow {
  id: string
  heading: string
  tiles: HomeTile[]
}

/** What a series' Play button does: continue an episode, the next one, the first, or the first again. */
export interface SeriesPlay {
  action: 'continue' | 'next' | 'start' | 'again'
  tile: HomeTile
}

/** A session as Now playing lists it. */
export interface NowPlayingSession {
  sessionId: string
  userId: number
  userName: string | null
  itemId: number
  titleId?: number
  title?: string
  season?: number | null
  episode?: number | null
  episodeName?: string | null
  method: 'direct' | 'remux' | 'transcode'
  reasons: string[]
  hardware: string | null
  position: number
  duration: number
  seconds: number
  counters: {
    ffmpegRuns: number
    segmentsMade: number
    speed: number | null
    viewerAt: number
    readyAhead: number
    madeAhead: number
    runs: number
    runsWorking: number
  }
}

/** One sitting in the watch history. */
export interface WatchedPlay {
  id: number
  userId: number
  userName: string
  titleId: number | null
  titleName: string
  itemName: string | null
  startedAt: number
  endedAt: number
  seconds: number
  position: number
  duration: number | null
  finished: boolean
  device: string
  remote: boolean
  method: 'direct' | 'remux' | 'transcode'
  reasons: string[]
  videoCodec: string | null
  height: number | null
  hardware: string | null
}

export interface WatchHistoryFilters {
  users: { id: number; name: string }[]
  libraries: { id: number; name: string }[]
  devices: string[]
}

/** The conversion work, in 1080p conversions. */
export interface StreamingLoad {
  budget: number
  inUse: number
  working: number
  admitting: number
}

export interface ContinueItem {
  itemId: number
  position: number
  duration: number | null
  titleId: number
  titleName: string
  posterPath: string | null
  itemName: string | null
  seasonNumber: number | null
  episodeNumber: number | null
}

export interface PlayPosition {
  itemId: number
  position: number
  duration: number | null
  updatedAt: number
}

export const api = {
  /** `query` as `discoverQuery` makes it. */
  discover: (query: string, cursor: string) => request<DiscoverPage>('GET', `/discover?${query}${cursor && `&cursor=${cursor}`}`),
  /** Anime at AniDB whose names hold the words. */
  searchAnidb: (q: string) => request<{ results: AnidbResult[] }>('GET', `/anidb/search?q=${encodeURIComponent(q)}`),
  /** Add an anime found at AniDB; it is read in the background. */
  addAnidb: (aid: number, body: { libraryId?: number; request: boolean }) => request<{ jobId: number; library: string }>('POST', `/anidb/${aid}/add`, body),
  /** How the add of an anime from AniDB went. */
  anidbAdded: (job: number) =>
    request<{ state: 'adding' } | { state: 'added'; titleId: number } | { state: 'failed'; reason: string }>('GET', `/anidb/added/${job}`),
  discoverFilters: (kind: MediaKind) => request<{ genres: { id: number; name: string }[] }>('GET', `/discover/filters?kind=${kind}`),
  notices: () => request<{ notices: Notice[]; unread: number }>('GET', '/notices'),
  readNotices: () => request<{ ok: boolean }>('POST', '/notices/read'),
  notifyAddress: () => request<{ kind: NotifyKind | null; host: string | null }>('GET', '/account/notify'),
  setNotifyAddress: (kind: NotifyKind, url: string) => request<{ kind: NotifyKind | null; host: string | null }>('PUT', '/account/notify', { kind, url }),
  testNotifyAddress: () => request<{ ok: boolean }>('POST', '/account/notify/test'),
  watchlist: () => request<{ saved: SearchResult[] }>('GET', '/watchlist'),
  saveForLater: (result: Pick<SearchResult, 'kind' | 'tmdbId' | 'name' | 'year' | 'posterPath'>) => request<{ ok: boolean }>('POST', '/watchlist', result),
  forgetSaved: (kind: MediaKind, tmdbId: number) => request<{ ok: boolean }>('DELETE', `/watchlist/${kind}/${tmdbId}`),
  problems: () => request<{ problems: Problem[] }>('GET', '/problems'),
  reportProblem: (itemId: number, kind: ProblemKind, note: string) => request<{ problem: Problem }>('POST', '/problems', { itemId, kind, note }),
  resolveProblem: (id: number, action: 'replace' | 'subtitles' | 'close') => request<{ problem: Problem }>('PUT', `/problems/${id}/resolve`, { action }),
  discoverTitle: (kind: MediaKind, tmdbId: number) => request<DiscoverDetail>('GET', `/discover/${kind}/${tmdbId}`),
  collection: (id: number) => request<Collection>('GET', `/collections/${id}`),
  requestCollection: (id: number, libraryId?: number) =>
    request<{ requested: number; skipped: number; stopped: string | null }>('POST', `/collections/${id}/request${libraryId ? `?libraryId=${libraryId}` : ''}`),
  person: (id: number) => request<Person>('GET', `/people/${id}`),
  titles: (kind?: string) => request<{ titles: TitleSummary[] }>('GET', `/titles${kind ? `?kind=${kind}` : ''}`),
  title: (id: number) => request<{ title: TitleDetail }>('GET', `/titles/${id}`),
  refreshTitle: (id: number) => request<{ title: TitleDetail; added: number }>('POST', `/titles/${id}/refresh`),
  assignFile: (libraryId: number, path: string, itemId: number) => request<{ ok: boolean }>('POST', `/libraries/${libraryId}/assign`, { path, itemId }),
  scanLibrary: (id: number) => request<{ jobId: number }>('POST', `/libraries/${id}/scan`),
  lastScan: (id: number) => request<{ scan: LibraryScan | null }>('GET', `/libraries/${id}/scan`),
  removeTitle: (id: number) => request<{ ok: boolean; freedBytes: number }>('DELETE', `/titles/${id}`),
  libraries: () => request<{ libraries: Library[] }>('GET', '/libraries'),
  /** The server's default order, for the admin's sorting. */
  librariesInDefaultOrder: () => request<{ libraries: Library[] }>('GET', '/libraries?order=default'),
  setLibraryOrder: (ids: number[]) => request<{ libraries: Library[] }>('PUT', '/libraries/order', { ids }),
  createLibrary: (body: {
    name: string
    kind: LibraryKind
    retention: Retention
    qualityProfileId: number
    /** A folder inside the media folder. Left out: named after the library. */
    folder?: string
    keepAhead?: number
    seasonFolders?: boolean
    bySeason?: boolean
    makeDefault?: boolean
    typeSettings?: TypeSettings
  }) => request<{ library: Library }>('POST', '/libraries', body),
  setTypeSettings: (id: number, settings: TypeSettings) => request<{ library: Library }>('PUT', `/libraries/${id}/type-settings`, settings),
  renameLibrary: (id: number, name: string) => request<{ library: Library }>('PUT', `/libraries/${id}/name`, { name }),
  updateLibrary: (
    id: number,
    body: {
      retention: Retention
      keepAhead: number | null
      qualityProfileId: number
    },
  ) => request<{ library: Library }>('PUT', `/libraries/${id}`, body),
  setReleasePreferences: (id: number, body: { preferences: string[]; required: string[]; forbidden: string[]; sameGroup: boolean }) =>
    request<{ library: Library }>('PUT', `/libraries/${id}/preferences`, body),
  /** Put a title in the catalogue without requesting it. */
  addTitle: (body: { tmdbId: number; kind: MediaKind; libraryId?: number }) => request<{ title: TitleDetail }>('POST', '/titles', body),
  setTitleRetention: (id: number, retention: Retention | null) => request<{ title: TitleDetail }>('PUT', `/titles/${id}/retention`, { retention }),
  /** A title's own quality profile, or null to follow its library's. */
  setTitleQualityProfile: (id: number, qualityProfileId: number | null) =>
    request<{ title: TitleDetail }>('PUT', `/titles/${id}/quality-profile`, { qualityProfileId }),
  setLibraryIndexers: (id: number, body: { indexers: number[]; indexersOnly: boolean }) =>
    request<{ library: Library }>('PUT', `/libraries/${id}/indexers`, body),
  setConversion: (id: number, convert: Conversion | null) => request<{ library: Library }>('PUT', `/libraries/${id}/convert`, { convert }),
  setBySeason: (id: number, bySeason: boolean) => request<{ library: Library }>('PUT', `/libraries/${id}/by-season`, { bySeason }),
  setSeasonFolders: (id: number, seasonFolders: boolean) => request<{ library: Library }>('PUT', `/libraries/${id}/season-folders`, { seasonFolders }),
  setTitlePreferences: (id: number, body: { preferences: string[]; required: string[]; forbidden: string[] }) =>
    request<{ title: TitleDetail }>('PUT', `/titles/${id}/preferences`, body),
  /** `withTitles` also takes the library's titles out of the catalogue; their files stay on disk. */
  deleteLibrary: (id: number, withTitles = false) => request<{ ok: boolean }>('DELETE', `/libraries/${id}${withTitles ? '?withTitles=true' : ''}`),
  setDefaultLibrary: (id: number) => request<{ library: Library }>('PUT', `/libraries/${id}/default`),
  moveTitle: (id: number, libraryId: number) => request<{ title: TitleDetail; moved: number }>('PUT', `/titles/${id}/library`, { libraryId }),
  qualityProfiles: () => request<{ qualityProfiles: QualityProfile[]; qualities: string[] }>('GET', '/quality-profiles'),
  createQualityProfile: (body: QualityProfileInput) => request<{ qualityProfile: QualityProfile }>('POST', '/quality-profiles', body),
  updateQualityProfile: (id: number, body: QualityProfileInput) => request<{ qualityProfile: QualityProfile }>('PUT', `/quality-profiles/${id}`, body),
  deleteQualityProfile: (id: number) => request<{ ok: boolean }>('DELETE', `/quality-profiles/${id}`),
  customFormats: () => request<{ customFormats: CustomFormat[] }>('GET', '/custom-formats'),
  createCustomFormat: (body: Omit<CustomFormat, 'id'>) => request<{ customFormat: CustomFormat }>('POST', '/custom-formats', body),
  updateCustomFormat: (id: number, body: Omit<CustomFormat, 'id'>) => request<{ customFormat: CustomFormat }>('PUT', `/custom-formats/${id}`, body),
  deleteCustomFormat: (id: number) => request<{ ok: boolean }>('DELETE', `/custom-formats/${id}`),
  explainName: (name: string, sizeGb: number | null) =>
    request<NameExplanation>('POST', '/custom-formats/explain', {
      name,
      sizeGb,
    }),
  requests: (all = false) =>
    request<{
      requests: MediaRequest[]
      activeJitTitles: number
      activeTitleLimit: number
    }>('GET', `/requests${all ? '?all=true' : ''}`),
  addArtist: (mbid: string, libraryId?: number) => request<{ title: TitleDetail }>('POST', '/artists', { mbid, libraryId }),
  createRequest: (body: { titleId?: number; tmdbId?: number; kind?: MediaKind; libraryId?: number; itemIds?: number[]; scope?: Partial<RequestScope> }) =>
    request<{ request: MediaRequest }>('POST', '/requests', body),
  pendingRequests: () => request<{ requests: PendingRequest[] }>('GET', '/requests/pending'),
  approveRequest: (id: number) => request<{ request: MediaRequest }>('POST', `/requests/${id}/approve`),
  declineRequest: (id: number) => request<{ ok: boolean }>('POST', `/requests/${id}/decline`),
  cancelRequest: (id: number) => request<{ ok: boolean }>('DELETE', `/requests/${id}`),
  /** Take back the open requests on a title: every one for an admin, else the caller's own. */
  cancelTitleRequests: (titleId: number) => request<{ cancelled: number }>('DELETE', `/titles/${titleId}/requests`),
  playLinks: (titleId: number) => request<{ links: { server: string; kind: MediaServerKind; url: string }[] }>('GET', `/titles/${titleId}/play`),
  /** Start watching an item in AlphaReign (contract draft 1, docs/streaming/api.md). */
  playStart: (body: PlayStart) => request<PlaySession>('POST', '/play/sessions', body),
  /** Keep what was picked in the menu for the whole show. */
  chooseTracks: (titleId: number, choice: { subtitle?: TrackWanted | 'off' | null; audio?: TrackWanted | null }) =>
    request<{ remember: boolean }>('PUT', `/play/titles/${titleId}/choice`, choice),
  playProgress: (sessionId: string, body: { position: number; state: string; paused?: boolean; stalls?: number; stallMs?: number; lineBits?: number }) =>
    request<{ watched: boolean; larger?: { height: number } }>('POST', `/play/sessions/${sessionId}/progress`, body),
  /** `position` is stored with the end, so a report on its way cannot come too late. */
  playEnd: (sessionId: string, position?: number) =>
    request<void>('DELETE', `/play/sessions/${sessionId}${position === undefined ? '' : `?position=${position}`}`),
  playSessions: () => request<{ sessions: NowPlayingSession[]; load?: StreamingLoad }>('GET', '/play/sessions'),
  watchHistory: (query: string, cursor: number | null) =>
    request<{ plays: WatchedPlay[]; total: number; seconds: number; nextCursor: number | null }>(
      'GET',
      `/play/history?${query}${cursor === null ? '' : `&cursor=${cursor}`}`,
    ),
  watchHistoryFilters: () => request<WatchHistoryFilters>('GET', '/play/history/filters'),
  watchHistoryFile: (query: string) => `${serverBase()}/api/v1/play/history.csv?${query}`,
  playPosition: (itemId: number) => request<{ position: PlayPosition | null }>('GET', `/play/positions/${itemId}`),
  continueWatching: () => request<{ items: ContinueItem[] }>('GET', '/play/continue'),
  nextUp: () => request<{ items: ContinueItem[] }>('GET', '/play/next-up'),
  watchHome: (library?: number | null) => request<{ rows: HomeRow[] }>('GET', `/play/home${library ? `?library=${library}` : ''}`),
  profiles: () => request<ProfileList>('GET', '/profiles'),
  createProfile: (body: ProfileInput) => request<ProfileList>('POST', '/profiles', body),
  updateProfile: (id: number, body: ProfileInput) => request<ProfileList>('PUT', `/profiles/${id}`, body),
  removeProfile: (id: number) => request<ProfileList>('DELETE', `/profiles/${id}`),
  enterProfile: (id: number, pin?: string) => request<ProfileList>('POST', `/profiles/${id}/enter`, { pin }),
  setProfilePin: (pin: string, proof: { current?: string; password?: string }) => request<{ ok: boolean }>('PUT', '/profiles/pin', { pin, ...proof }),
  /** A stretch of the library, by the parameters of `listQuery`. */
  playLibrary: (query: string, from: number, limit: number) =>
    request<{ tiles: HomeTile[]; total: number }>('GET', `/play/library?${query}&limit=${limit}&cursor=${from}`),
  /** Where each letter begins in the list by name. */
  playLibraryLetters: (query: string) => request<{ letters: { letter: string; at: string; count: number }[] }>('GET', `/play/library/letters?${query}`),
  playLibraryFilters: (query: string) =>
    request<{ kinds: { kind: LibraryKind; count: number }[]; genres: { name: string; count: number }[]; decades: { from: number; count: number }[] }>(
      'GET',
      `/play/library/filters?${query}`,
    ),
  previews: () => request<PreviewStatus>('GET', '/previews'),
  setLibraryPreviews: (library: number, on: boolean) => request<{ on: boolean }>('PUT', `/libraries/${library}/previews`, { on }),
  readyAvatars: () => request<{ avatars: PersonPicture[] }>('GET', '/avatars/ready'),
  uploadAvatar: (picture: Blob) => request<{ avatar: PersonPicture | null }>('PUT', '/auth/avatar', picture),
  setReadyAvatar: (ready: string) => request<{ avatar: PersonPicture | null }>('PUT', '/auth/avatar', { ready }),
  clearAvatar: () => request<{ avatar: PersonPicture | null }>('DELETE', '/auth/avatar'),
  devices: () => request<{ devices: Device[] }>('GET', '/auth/devices'),
  revokeDevice: (id: number) => request<{ ok: boolean }>('DELETE', `/auth/devices/${id}`),
  deviceDownloads: () => request<{ downloads: DeviceDownload[] }>('GET', '/play/downloads/devices'),
  retryDeviceDownload: (id: number) => request<{ ok: boolean }>('POST', `/play/downloads/${id}/retry`),
  confirmDeviceCode: (code: string) => request<{ name: string }>('POST', '/auth/devices/code/confirm', { code }),
  titlePlay: (titleId: number, season?: number) =>
    request<{ play: SeriesPlay | null }>('GET', `/play/titles/${titleId}/play${season !== undefined ? `?season=${season}` : ''}`),
  followState: (titleId: number) => request<{ following: boolean; by: string | null }>('GET', `/titles/${titleId}/follow`),
  setFollow: (titleId: number, follow: boolean) => request<{ following: boolean; by: string | null }>('PUT', `/titles/${titleId}/follow`, { follow }),
  setRequestScope: (id: number, scope: RequestScope) => request<{ request: MediaRequest }>('PUT', `/requests/${id}/scope`, scope),
  setKeepAhead: (id: number, keepAhead: number | null) => request<{ request: MediaRequest }>('PUT', `/requests/${id}`, { keepAhead }),
  history: () => request<{ history: HistoryEntry[] }>('GET', '/history'),
  health: () => request<{ problems: HealthProblem[] }>('GET', '/system/health'),
  /** What the server says about itself; here only its version is used. */
  serverVersion: () => request<{ version: string }>('GET', '/system/status').then((status) => status.version),
  missing: () => request<{ items: MissingItem[] }>('GET', '/missing'),
  nightSearch: (run?: number) => request<NightReport>('GET', run === undefined ? '/night-search' : `/night-search?run=${run}`),
  /** Put the kept old files of a title back, or only that of one item. Nothing better is looked for then. */
  putBack: (titleId: number, itemId?: number) =>
    request<{ putBack: number; failed: { itemId: number; why: string }[]; undone: boolean }>('POST', '/night-search/put-back', { titleId, itemId }),
  beginNightSearch: () => request<{ started: boolean }>('POST', '/night-search'),
  setGoodEnough: (itemId: number, enough: boolean) => request<{ goodEnough: boolean }>(enough ? 'PUT' : 'DELETE', `/items/${itemId}/good-enough`),
  calendarFeed: () => request<{ path: string }>('GET', '/calendar/feed'),
  calendar: () => request<{ from: string; to: string; today: string; entries: CalendarEntry[] }>('GET', '/calendar'),
  home: (library?: number | null) => request<HomeSummary>('GET', `/home${library ? `?library=${library}` : ''}`),
  mediaServers: () => request<{ mediaServers: MediaServer[] }>('GET', '/media-servers'),
  importSources: () => request<{ sources: ImportSource[] }>('GET', '/import/sources'),
  testImportSource: (body: ImportSourceInput) => request<{ version: string }>('POST', '/import/sources/test', body),
  createImportSource: (body: ImportSourceInput) => request<{ source: ImportSource; version: string }>('POST', '/import/sources', body),
  deleteImportSource: (id: number) => request<{ ok: boolean }>('DELETE', `/import/sources/${id}`),
  runImportSource: (id: number, mode: ImportMode) => request<{ jobId: number }>('POST', `/import/sources/${id}/run`, { mode }),
  takeover: () => request<TakeoverPage>('GET', '/takeover'),
  takeoverRun: (id: number) => request<{ run: TakeoverRun }>('GET', `/takeover/${id}`),
  takeoverLines: (id: number, filter: TakeoverLineFilter) => {
    const query = new URLSearchParams(Object.entries(filter).map(([key, value]) => [key, String(value)]))
    return request<{ lines: TakeoverLine[]; next: number | null }>('GET', `/takeover/${id}/lines?${query}`)
  },
  previewTakeover: (choice: TakeoverRun['sources']) => request<{ run: TakeoverRun }>('POST', '/takeover/preview', choice),
  startTakeover: (id: number) => request<{ run: TakeoverRun }>('POST', `/takeover/${id}/import`),
  stopTakeover: (id: number) => request<{ run: TakeoverRun }>('POST', `/takeover/${id}/stop`),
  takeoverList: () => request<TakeoverListPage>('GET', '/takeover-list'),
  makeTakeoverList: (choices: Record<string, RuleSide>, into: Record<string, number | null>) =>
    request<{ newest: TakeoverList }>('POST', '/takeover-list', { choices, into }),
  stopTakeoverList: (id: number) => request<{ newest: TakeoverList }>('POST', `/takeover-list/${id}/stop`),
  takeoverListTitles: (id: number, what: ListWhat | null, after: number) =>
    request<{ titles: ListTitle[]; next: number | null }>('GET', `/takeover-list/${id}/titles?after=${after}${what ? `&what=${what}` : ''}`),
  takeoverListFiles: (id: number, title: number, what: ListWhat | null) =>
    request<{ files: ListFile[] }>('GET', `/takeover-list/${id}/titles/${title}${what ? `?what=${what}` : ''}`),
  takeoverListBeside: (id: number, title: number) => request<{ beside: ListBeside[] }>('GET', `/takeover-list/${id}/titles/${title}/beside`),
  takeoverGo: () => request<TakeoverGoPage>('GET', '/takeover-go'),
  checkTakeoverGo: (listId: number, scope: GoScope) =>
    request<{ apps: AppInTheWay[]; ahead: GoAhead }>(
      'GET',
      `/takeover-go/check?listId=${listId}${scope.libraryId ? `&libraryId=${scope.libraryId}` : ''}${scope.titleId ? `&titleId=${scope.titleId}` : ''}`,
    ),
  takeoverPlayers: () => request<{ players: TakeoverPlayer[] }>('GET', '/takeover-go/players'),
  /** `pressId`: the same one again gives the first answer and begins nothing (see lib/press-id.ts). */
  pressTakeoverGo: (listId: number, scope: GoScope, off: number[], pressId: string) =>
    request<GoPressed>('POST', '/takeover-go', { listId, ...scope, off, pressId }),
  resumeTakeoverGo: (id: number, off: number[], pressId: string) => request<GoPressed>('POST', `/takeover-go/${id}/resume`, { off, pressId }),
  pauseTakeoverGo: (id: number) => request<{ go: TakeoverGo }>('POST', `/takeover-go/${id}/pause`),
  stopTakeoverGo: (id: number) => request<{ go: TakeoverGo }>('POST', `/takeover-go/${id}/stop`),
  undoTakeoverGo: (id: number, titleId?: number) => request<{ titles: number }>('POST', `/takeover-go/${id}/undo`, { titleId }),
  takeoverGoTitles: (id: number, state: GoTitleState | null, after: number) =>
    request<{ titles: GoTitle[]; next: number | null }>('GET', `/takeover-go/${id}/titles?after=${after}${state ? `&state=${state}` : ''}`),
  takeoverDone: () => request<TakeoverDone>('GET', '/takeover-done'),
  takeoverMayStay: (kind: TakeoverDone['left'][number]['kind']) => request<TakeoverDone>('POST', '/takeover-done/may-stay', { kinds: [kind] }),
  importRuns: () => request<{ apps: Record<string, ImportRun> }>('GET', '/import/runs'),
  testMediaServer: (body: MediaServerInput) => request<{ server: MediaServerInfo }>('POST', '/media-servers/test', body),
  createMediaServer: (body: MediaServerInput) => request<{ mediaServer: MediaServer }>('POST', '/media-servers', body),
  updateMediaServer: (id: number, body: MediaServerInput) => request<{ mediaServer: MediaServer }>('PUT', `/media-servers/${id}`, body),
  deleteMediaServer: (id: number) => request<{ ok: boolean }>('DELETE', `/media-servers/${id}`),
  mediaServerOptions: (id: number) => request<{ server: MediaServerInfo }>('GET', `/media-servers/${id}/options`),
  setMediaServerLinks: (
    id: number,
    body: {
      libraries?: { libraryId: number; serverKey: string | null }[]
      account?: { serverUserId: string | null; serverUsername: string }
    },
  ) => request<{ mediaServer: MediaServer }>('PUT', `/media-servers/${id}/links`, body),
  plexSignIn: () => request<{ signIn: { id: number; authUrl: string } }>('POST', '/media-servers/plex/sign-in'),
  plexSignInServers: (pin: number) => request<{ approved: boolean; servers: PlexAccountServer[] }>('GET', `/media-servers/plex/sign-in/${pin}`),
  plexSignInAdd: (pin: number, body: { serverId: string; name: string }) =>
    request<{ mediaServer: MediaServer }>('POST', `/media-servers/plex/sign-in/${pin}`, body),
  webhookAddress: () => request<{ path: string }>('GET', '/media-servers/webhook'),
  notifications: () => request<NotificationList>('GET', '/notifications'),
  createNotification: (body: NotificationInput) => request<NotificationList>('POST', '/notifications', body),
  updateNotification: (id: number, body: NotificationInput) => request<NotificationList>('PUT', `/notifications/${id}`, body),
  deleteNotification: (id: number) => request<NotificationList>('DELETE', `/notifications/${id}`),
  testNotification: (id: number) => request<{ ok: boolean }>('POST', `/notifications/${id}/test`),
  syncMediaServers: () => request<{ report: SyncReport }>('POST', '/media-servers/sync'),
  blocklist: () => request<{ blocklist: Blocked[] }>('GET', '/blocklist'),
  unblock: (id: number) => request<{ ok: boolean }>('DELETE', `/blocklist/${id}`),
  clearBlocklist: (choice: BlocklistChoice) => request<{ removed: number }>('POST', '/blocklist/clear', choice),
  indexers: () => request<{ indexers: Indexer[] }>('GET', '/indexers'),
  testIndexer: (body: IndexerInput) => request<{ ok: boolean }>('POST', '/indexers/test', body),
  createIndexer: (body: IndexerInput) => request<{ indexer: Indexer }>('POST', '/indexers', body),
  updateIndexer: (id: number, body: IndexerInput) => request<{ indexer: Indexer }>('PUT', `/indexers/${id}`, body),
  setIndexerOptions: (id: number, body: IndexerOptions) => request<{ indexer: Indexer }>('PUT', `/indexers/${id}/options`, body),
  deleteIndexer: (id: number) => request<{ ok: boolean }>('DELETE', `/indexers/${id}`),
  usenetServers: () => request<{ servers: UsenetServer[] }>('GET', '/usenet-servers'),
  testUsenetServer: (body: UsenetServerInput) => request<{ ok: boolean }>('POST', '/usenet-servers/test', body),
  createUsenetServer: (body: UsenetServerInput) => request<{ server: UsenetServer }>('POST', '/usenet-servers', body),
  updateUsenetServer: (id: number, body: UsenetServerInput) => request<{ server: UsenetServer }>('PUT', `/usenet-servers/${id}`, body),
  deleteUsenetServer: (id: number) => request<{ ok: boolean }>('DELETE', `/usenet-servers/${id}`),
  downloads: () => request<{ downloads: Download[] }>('GET', '/downloads'),
  downloadsSummary: () => request<{ summary: QueueSummary }>('GET', '/downloads/summary'),
  downloadNext: (id: number) => request<{ ok: boolean }>('POST', `/downloads/${id}/next`),
  /** Pause every download, for good or for some minutes, or let them go on. */
  pauseDownloads: (paused: boolean, minutes?: number) => request<{ paused: boolean; until: number | null }>('POST', '/downloads/pause', { paused, minutes }),
  backups: () => request<{ backups: Backup[]; folder: string }>('GET', '/system/backups'),
  makeBackup: () => request<{ backups: Backup[] }>('POST', '/system/backups'),
  cancelDownload: (id: number) => request<{ ok: boolean }>('POST', `/downloads/${id}/cancel`),
  releases: (itemId: number) => request<{ releases: Release[] }>('GET', `/items/${itemId}/releases`),
  searchItem: (itemId: number) => request<{ jobId: number }>('POST', `/items/${itemId}/search`),
  /** Look for the subtitles of an item now. */
  wrongSubtitles: (itemId: number) => request<{ removed: number }>('POST', `/items/${itemId}/subtitles/wrong`),
  setSubtitleLanguages: (id: number, languages: string | null) => request<{ library: Library }>('PUT', `/libraries/${id}/subtitle-languages`, { languages }),
  findSubtitles: (itemId: number) => request<{ jobId: number }>('POST', `/items/${itemId}/subtitles`),
  /** Remove the file of a movie or an episode by hand. */
  deleteItemFile: (itemId: number, options: { searchAgain: boolean; block: boolean }) =>
    request<{ ok: boolean; freedBytes: number }>('DELETE', `/items/${itemId}/file?searchAgain=${options.searchAgain}&block=${options.block}`),
  /** Remove every file of a title, or of one season of it. */
  deleteTitleFiles: (titleId: number, body: { season?: number; searchAgain: boolean; block: boolean }) =>
    request<{ ok: boolean; files: number; freedBytes: number }>('POST', `/titles/${titleId}/files/delete`, body),
  /** Search now for everything of a title, or of one season, that has aired and has no file. */
  searchTitle: (titleId: number, body: { season?: number }) => request<{ ok: boolean; searching: number }>('POST', `/titles/${titleId}/search`, body),
  lookForReleases: (itemId: number) => request<{ found: number; releases: Release[] }>('POST', `/items/${itemId}/releases/refresh`),
  grabRelease: (releaseId: number) => request<{ outcome: unknown }>('POST', `/releases/${releaseId}/grab`),
  watchedItems: (titleId: number) => request<{ itemIds: number[] }>('GET', `/titles/${titleId}/watched`),
  markWatchedMany: (titleId: number, itemIds: number[], watched: boolean) =>
    request<{ changed: number; itemIds: number[] }>('PUT', `/titles/${titleId}/watched`, { itemIds, watched }),
  markWatched: (itemId: number) => request<{ ok: boolean }>('POST', `/items/${itemId}/watched`),
  markUnwatched: (itemId: number) => request<{ ok: boolean }>('DELETE', `/items/${itemId}/watched`),
  clearPosition: (itemId: number) => request<void>('DELETE', `/play/positions/${itemId}`),

  preferences: () => request<{ preferences: Preferences }>('GET', '/auth/preferences'),
  setPreferences: (body: Preferences) => request<{ preferences: Preferences }>('PUT', '/auth/preferences', body),
  setupStatus: () => request<SetupStatus>('GET', '/setup'),
  setup: (username: string, password: string) => request<{ user: User }>('POST', '/setup', { username, password }),
  login: (username: string, password: string) => request<{ user: User }>('POST', '/auth/login', { username, password }),
  logout: () => request<{ ok: boolean }>('POST', '/auth/logout'),
  signInProviders: () => request<{ providers: SignInProvider[] }>('GET', '/auth/providers'),
  jellyfinSignIn: (serverId: number, username: string, password: string) => request<{ user: User }>('POST', '/auth/jellyfin', { serverId, username, password }),
  plexSignInStart: () => request<{ signIn: { ticket: string; authUrl: string } }>('POST', '/auth/plex'),
  plexSignInCheck: (ticket: string) => request<{ approved: boolean; user?: User }>('GET', `/auth/plex/${ticket}`),
  myLinks: () => request<{ servers: { id: number; kind: 'plex' | 'jellyfin'; name: string; linkedAs: string | null }[] }>('GET', '/auth/links'),
  linkJellyfin: (serverId: number, username: string, password: string) =>
    request<{ ok: boolean }>('POST', '/auth/links/jellyfin', { serverId, username, password }),
  linkPlex: (ticket: string) => request<{ approved: boolean }>('POST', `/auth/links/plex/${ticket}`),
  unlinkServer: (serverId: number) => request<{ ok: boolean }>('DELETE', `/auth/links/${serverId}`),
  changePassword: (current: string, next: string) => request<{ ok: boolean }>('PUT', '/auth/password', { current, new: next }),
  users: () => request<{ users: Account[] }>('GET', '/users'),
  createUser: (body: { username: string; password: string; role: 'admin' | 'user' }) => request<{ users: Account[] }>('POST', '/users', body),
  updateUser: (
    id: number,
    body: {
      role?: 'admin' | 'user'
      disabled?: boolean
      password?: string
      titleLimit?: number
      allLibraries?: boolean
      libraries?: number[]
      hiddenLibraries?: number[]
      remoteMaxMbps?: number
    },
  ) => request<{ users: Account[] }>('PUT', `/users/${id}`, body),
  deleteUser: (id: number) => request<{ users: Account[] }>('DELETE', `/users/${id}`),
  setLibraryView: (hidden: number[]) => request<{ hidden: number[] }>('PUT', '/auth/library-view', { hidden }),
  me: () => request<{ user: User; streaming?: boolean; profile?: { id: number; name: string } | null }>('GET', '/auth/me'),
  systemStatus: () => request<SystemStatus>('GET', '/system/status'),
  siteDefinitions: () => request<{ definitions: SiteDefinition[] }>('GET', '/indexers/definitions'),
  updateSiteDefinitions: () => request<{ count: number }>('POST', '/indexers/definitions'),
  testSite: (body: SiteInput) => request<{ ok: boolean; found: number }>('POST', '/indexers/sites/test', body),
  /** What is saved for a site, without its secrets. */
  siteSettings: (id: number) => request<{ definitionId: string; config: Record<string, string>; savedSecrets: string[] }>('GET', `/indexers/${id}/site`),
  updateSite: (id: number, body: SiteInput) => request<{ indexer: Indexer }>('PUT', `/indexers/${id}/site`, body),
  createSite: (body: SiteInput) => request<{ indexer: Indexer }>('POST', '/indexers/sites', body),
  /** A button the server describes, such as a test of what is saved. */
  settingAction: (action: SettingAction) => request<{ message: string }>(action.method, action.path, {}),
  testTmdb: (key?: string) => request<{ ok: boolean; message: string }>('POST', '/tmdb/test', { key: key ?? '' }),
  folders: (path: string) => request<FolderList>('GET', `/system/folders?path=${encodeURIComponent(path)}`),
  settings: () => request<Settings>('GET', '/settings'),
  updateSetting: (key: string, value: SettingValue) => request<Settings>('PUT', `/settings/${encodeURIComponent(key)}`, { value }),
  regenerateApiKey: () => request<{ apiKey: string }>('POST', '/settings/api-key'),
  jobs: () => request<{ jobs: Job[]; schedules: Schedule[] }>('GET', '/jobs'),
}

/** A video in a title's folder that AlphaReign does not know yet, with its best guess. */
export interface ImportFile {
  /** Its path inside the library folder: what the import is told. */
  path: string
  /** Its path inside the title's folder, to show. */
  name: string
  sizeBytes: number
  quality: string | null
  /** Why it cannot be played, when it cannot be read as a video. */
  unreadable: string | null
  /** The items it holds, best guess. */
  guess: number[]
  /** How the guess was made. */
  how: 'name' | 'number' | 'folder' | 'order' | 'none'
  note: string | null
  /** Subtitle files beside it that go along. */
  subtitles: number
}

/** A folder the title's files go in. */
export interface TitleFolder {
  /** From the media folder down, the library's folder first: "Shows/Dark (2017)/Season 01". */
  path: string
  /** The season it is for, 0 for the specials; null for the title's own folder. */
  season: number | null
  exists: boolean
}

export interface TitleFolders {
  /** The title's own folder. */
  path: string
  folders: TitleFolder[]
  /** Every one of them is there. */
  complete: boolean
}

export interface ImportScan {
  /** Where to copy files for this title. */
  folder: string
  folders: string[]
  titleFolders: TitleFolders
  files: ImportFile[]
}

export interface ImportOutcome {
  path: string
  imported: boolean
  message: string
  placedAs: string | null
}

export const importFilesApi = {
  scan: (titleId: number) => request<{ scan: ImportScan }>('GET', `/titles/${titleId}/import-files`),
  makeFolders: (titleId: number) => request<{ made: number; titleFolders: TitleFolders }>('POST', `/titles/${titleId}/import-folders`),
  run: (titleId: number, files: { path: string; itemIds: number[]; replace: boolean }[], stopDownloads: boolean) =>
    request<{ outcomes: ImportOutcome[] }>('POST', `/titles/${titleId}/import-files`, { files, stopDownloads }),
}

/** One move of "Rename to the current naming". Paths are inside the library folder. */
export interface RenameStep {
  kind: 'folder' | 'file'
  from: string
  to: string
  /** Why it would be skipped, or was. */
  problem: string | null
}

export interface RenamePlan {
  titleId: number
  titleName: string
  steps: RenameStep[]
}

export interface RenameReport {
  done: RenameStep[]
  skipped: RenameStep[]
}

export const renameApi = {
  titlePlan: (titleId: number) => request<{ plan: RenamePlan }>('GET', `/titles/${titleId}/rename`),
  renameTitle: (titleId: number) => request<{ report: RenameReport }>('POST', `/titles/${titleId}/rename`),
  libraryPlans: (libraryId: number) => request<{ plans: RenamePlan[] }>('GET', `/libraries/${libraryId}/rename`),
  renameLibrary: (libraryId: number) => request<{ report: RenameReport }>('POST', `/libraries/${libraryId}/rename`),
}

/** What a conversion profile makes: a file kept beside the original. */
export interface ConversionSettings {
  copyPicture: boolean
  /** 2160, 1080, 720, or 0 for as it is. */
  maxHeight: number
  /** Megabits a second; 0 for no limit. */
  maxMbps: number
  quality: 18 | 21 | 24
  onlySmaller: boolean
  surround: boolean
  atmosFirst: boolean
  /** HDR becomes SDR. */
  sdr?: boolean
}

export interface ConversionProfile {
  id: number
  name: string
  builtIn: boolean
  settings: ConversionSettings
  goOn: boolean
  libraryCount: number
  titleCount: number
  /** Versions it made before it was changed. */
  older: number
}

export interface VersionRow {
  id: number
  itemId: number
  titleId: number | null
  titleName: string | null
  seasonNumber: number | null
  episodeNumber: number | null
  itemName: string | null
  profileId: number | null
  /** The name of its profile. */
  name: string
  state: 'waiting' | 'making' | 'ready' | 'left' | 'failed'
  reason: string | null
  sizeBytes: number | null
  sourceBytes: number | null
  width: number | null
  height: number | null
  copied: boolean
  /** It is made anew, and in use until then. */
  again: boolean
  /** Devices of different kinds could not play it: nobody gets it. */
  playFailed: boolean
  /** Devices that could not play it. */
  failedOn: string[]
  updatedAt: number
}

export interface VersionEstimate {
  files: number
  make: number
  sampleOnly: number
  native: number
  unread: number
  secondsLow: number
  secondsHigh: number
  bytesLow: number
  bytesHigh: number
  /** Of the versions that go when these are made anew. */
  replacesBytes: number
  /** How many films the numbers come from: tested, and made whole. */
  tested: number
  made: number
  testing: { done: number; of: number } | null
  waitsFor: 'playback' | 'download' | null
  freeBytes: number | null
}

export interface VersionActivity {
  paused: boolean
  waitsFor: 'paused' | 'playback' | 'download' | 'night' | 'space' | null
  making: VersionRow | null
  progress: { id: number; step: 'sample' | 'convert' | 'check'; progress: number; speed: number | null; secondsLeft: number | null } | null
  waiting: VersionRow[]
  ready: VersionRow[]
  left: VersionRow[]
  failed: VersionRow[]
  counts: Partial<Record<VersionRow['state'], { files: number; bytes: number }>>
  toLookAt: { profileId: number; name: string; waiting: number }[]
}

/** Whose versions: a library's or a title's. */
export interface VersionOwner {
  kind: 'libraries' | 'titles'
  id: number
}

export const versionsApi = {
  profiles: () => request<{ profiles: ConversionProfile[] }>('GET', '/conversion-profiles'),
  createProfile: (body: { name: string; settings: ConversionSettings }) => request<{ profile: ConversionProfile }>('POST', '/conversion-profiles', body),
  updateProfile: (id: number, body: { name: string; settings: ConversionSettings }) =>
    request<{ profile: ConversionProfile }>('PUT', `/conversion-profiles/${id}`, body),
  deleteProfile: (id: number) => request<{ ok: boolean }>('DELETE', `/conversion-profiles/${id}`),
  goOn: (id: number) => request<{ ok: boolean }>('POST', `/conversion-profiles/${id}/go-on`),
  cancelExisting: (id: number) => request<{ cancelled: number }>('DELETE', `/conversion-profiles/${id}/waiting`),
  library: (id: number) => request<{ profileIds: number[] }>('GET', `/libraries/${id}/versions`),
  title: (id: number) => request<{ own: boolean; profileIds: number[]; versions: VersionRow[] }>('GET', `/titles/${id}/versions`),
  /** Null, for a title: as its library. */
  setProfiles: (of: VersionOwner, profileIds: number[] | null) => request<{ profileIds: number[] }>('PUT', `/${of.kind}/${of.id}/versions`, { profileIds }),
  estimate: (of: VersionOwner, profileId: number) =>
    request<{ estimate: VersionEstimate }>('GET', `/${of.kind}/${of.id}/versions/estimate?profileId=${profileId}`),
  /** Tries a few of the files, so that the numbers come from them. */
  test: (of: VersionOwner, profileId: number) => request<{ ok: boolean }>('POST', `/${of.kind}/${of.id}/versions/estimate?profileId=${profileId}`),
  estimateOf: (profileId: number, files: 'older' | 'waiting') =>
    request<{ estimate: VersionEstimate }>('GET', `/conversion-profiles/${profileId}/estimate?files=${files}`),
  testOf: (profileId: number, files: 'older' | 'waiting') => request<{ ok: boolean }>('POST', `/conversion-profiles/${profileId}/estimate?files=${files}`),
  makeAgain: (profileId: number) => request<{ files: number }>('POST', `/conversion-profiles/${profileId}/again`),
  convertExisting: (of: VersionOwner, profileId: number) => request<{ files: number }>('POST', `/${of.kind}/${of.id}/versions`, { profileId }),
  activity: () => request<VersionActivity>('GET', '/versions'),
  pause: (paused: boolean) => request<{ paused: boolean }>('PUT', '/versions/paused', { paused }),
  remove: (id: number) => request<{ ok: boolean }>('DELETE', `/versions/${id}`),
  retry: (id: number) => request<{ ok: boolean }>('POST', `/versions/${id}/retry`),
}

/** A rule for files that are not wanted. */
export interface FileRule {
  id: number
  name: string
  /** It came with AlphaReign: its name and what it is for stay. */
  readyMade: boolean
  condition: string
  value: string
  action: 'mark' | 'convert' | 'replace'
  profileId: number | null
  /** None: every library. */
  libraryIds: number[]
  enabled: boolean
}

export type FileRuleInput = Omit<FileRule, 'id' | 'readyMade'>

/** The files that are there and that a rule would meet. */
export interface FileRuleFound {
  ruleId: number
  files: number
  bytes: number
  leftAlone: number
  unread: number
  list: {
    mediaFileId: number
    titleId: number
    titleName: string
    seasonNumber: number | null
    episodeNumber: number | null
    quality: string | null
    bytes: number
    found: string
  }[]
}

/** A file a rule met, and what became of it. */
export interface FileCase {
  mediaFileId: number
  itemId: number
  titleId: number
  titleName: string
  seasonNumber: number | null
  episodeNumber: number | null
  ruleId: number | null
  ruleName: string
  state: 'marked' | 'converting' | 'searching' | 'downloading' | 'given_up' | 'kept' | 'solved'
  found: string
  note: string | null
  since: number
  updatedAt: number
  nextSearchAt: number | null
  tries: number
  release: string | null
  /** The release is a season pack: only the episodes a rule met are taken from it. */
  pack: boolean
  /** The new file is here and is read to its end before it takes the old one's place. */
  check?: { progress: number; speed: number | null; secondsLeft: number | null; onChip: boolean; waitsFor: 'playback' | 'download' | null } | null
  /** Another release that is right but some minutes shorter. It waits for a person until `until`. */
  offer: { release: string; why: string; pack: boolean; whole: boolean; episodes: number; until: number } | null
  versionState: VersionRow['state'] | null
  versionReason: string | null
}

export const fileRulesApi = {
  rules: () => request<{ rules: FileRule[] }>('GET', '/file-rules'),
  create: (body: FileRuleInput) => request<{ rule: FileRule }>('POST', '/file-rules', body),
  update: (id: number, body: FileRuleInput) => request<{ rule: FileRule }>('PUT', `/file-rules/${id}`, body),
  remove: (id: number) => request<{ ok: boolean }>('DELETE', `/file-rules/${id}`),
  found: () => request<{ found: FileRuleFound[] }>('GET', '/file-rules/found'),
  startExisting: (id: number) => request<{ started: number }>('POST', `/file-rules/${id}/existing`),
  cases: () => request<{ cases: FileCase[] }>('GET', '/file-rules/cases'),
  title: (id: number) => request<{ on: boolean; cases: FileCase[] }>('GET', `/titles/${id}/file-rules`),
  setTitle: (id: number, on: boolean) => request<{ on: boolean; cases: FileCase[] }>('PUT', `/titles/${id}/file-rules`, { on }),
  keep: (mediaFileId: number) => request<{ ok: boolean }>('POST', `/media-files/${mediaFileId}/keep`),
  doNotKeep: (mediaFileId: number) => request<{ ok: boolean }>('DELETE', `/media-files/${mediaFileId}/keep`),
  searchAgain: (mediaFileId: number) => request<{ ok: boolean }>('POST', `/media-files/${mediaFileId}/search-another`),
  takeShorter: (mediaFileId: number) => request<{ files: number }>('POST', `/media-files/${mediaFileId}/take-shorter`),
}
