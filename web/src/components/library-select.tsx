import type { Library } from '@/lib/api'
import { selectClass } from '@/lib/styles'
import { cn } from '@/lib/utils'

/** Choose one of several libraries of the same kind. */
export function LibrarySelect({
  options,
  value,
  onChange,
  label,
  disabled,
  className,
}: {
  options: Library[]
  value: number | undefined
  onChange: (id: number) => void
  label: string
  disabled?: boolean
  className?: string
}) {
  return (
    <select
      aria-label={label}
      title={label}
      className={cn(selectClass, 'h-8 w-full text-xs', className)}
      value={value ?? ''}
      disabled={disabled}
      onChange={(e) => onChange(Number(e.target.value))}
    >
      {options.map((library) => (
        <option key={library.id} value={library.id}>
          {library.name}
        </option>
      ))}
    </select>
  )
}
