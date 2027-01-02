import type { Library, Retention } from './api.ts'

/** What is asked before a library changes from keeping its files to just-in-time. Null: nothing is lost by the change. */
export function toJustInTime(library: Pick<Library, 'name' | 'retention' | 'titleCount'>, to: Retention): string | null {
  if (library.retention !== 'keep' || to !== 'jit') return null
  const titles = `${library.titleCount.toLocaleString()} ${library.titleCount === 1 ? 'title' : 'titles'}`
  return `Change ${library.name} to just-in-time?\n\nIt has ${titles}. A file is then deleted from the disk after everyone who asked for it has watched it. This can also count for files that were watched before.`
}
