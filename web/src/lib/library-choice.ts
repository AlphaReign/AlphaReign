/** The library a new title goes in, out of those of its kind: the one picked now, else the one
 *  picked last time, else the default, else the first. A library that is gone is passed over. */
export function chooseLibrary<T extends { id: number; isDefault: boolean }>(options: T[], picked: number | null, remembered: number | null): T | undefined {
  return (
    options.find((library) => library.id === picked) ??
    options.find((library) => library.id === remembered) ??
    options.find((library) => library.isDefault) ??
    options[0]
  )
}

/** Where the browser keeps the library last picked for a kind. */
export function rememberedKey(kind: string): string {
  return `alphareign.library.${kind}`
}

/** A remembered id as stored, or null when there is none or it is not a number. */
export function readRemembered(raw: string | null): number | null {
  const id = raw === null ? NaN : Number(raw)
  return Number.isInteger(id) && id > 0 ? id : null
}
