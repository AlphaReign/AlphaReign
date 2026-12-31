import { useState } from 'react'

import { Input } from '@/components/ui/input'
import { yearFields, yearsOf } from '@/lib/discover-view'

/** The first and the last year to show; either may be empty. It counts once a year has its four digits. */
export function YearRange({ value, onChange }: { value: string | undefined; onChange: (year: string | undefined) => void }) {
  const [draft, setDraft] = useState<{ base: string | undefined; fields: [string, string] } | null>(null)
  const fields = draft && draft.base === value ? draft.fields : yearFields(value)
  const field = (place: 0 | 1, name: string) => (
    <Input
      inputMode="numeric"
      aria-label={place === 0 ? 'From year' : 'To year'}
      placeholder={name}
      maxLength={4}
      className="h-9 w-16 px-2 text-center"
      value={fields[place]}
      onChange={(e) => {
        const next: [string, string] = [...fields]
        next[place] = e.target.value.replace(/\D/g, '')
        const whole = next.every((year) => year === '' || year.length === 4)
        const year = whole ? yearsOf(...next) : value
        // Half a year stays in the field and changes nothing yet.
        setDraft({ base: year, fields: next })
        if (year !== value) onChange(year)
      }}
    />
  )
  return (
    <div role="group" aria-label="Year" className="flex items-center gap-1.5 text-sm text-muted-foreground">
      <span>Year</span>
      {field(0, 'from')}
      <span aria-hidden>–</span>
      {field(1, 'to')}
    </div>
  )
}
