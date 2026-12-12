import { ArrowDownIcon, ArrowUpIcon, GripVerticalIcon } from 'lucide-react'
import { useRef, useState, type ReactNode, type PointerEvent as ReactPointerEvent, type KeyboardEvent } from 'react'

import { Button } from '@/components/ui/button'

/**
 * A list that is put in order by dragging the handle (mouse or finger: pointer events, which also
 * work on phones, where HTML drag and drop does not), or with the keyboard: arrow keys on the
 * handle, or the Move up / Move down buttons. `onChange` gets the new order when a move ends.
 */
export function SortableList<T>({
  items,
  id,
  name,
  render,
  onChange,
  disabled,
}: {
  items: T[]
  id: (item: T) => number
  /** What the item is called, for the buttons' labels. */
  name: (item: T) => string
  render: (item: T) => ReactNode
  onChange: (next: T[]) => void
  disabled?: boolean
}) {
  const [dragging, setDragging] = useState<{ order: T[]; index: number } | null>(null)
  const rows = useRef<(HTMLLIElement | null)[]>([])
  const shown = dragging?.order ?? items

  const move = (from: number, to: number) => {
    if (to < 0 || to >= items.length || from === to) return
    const next = [...items]
    const [moved] = next.splice(from, 1)
    next.splice(to, 0, moved)
    onChange(next)
  }

  const start = (event: ReactPointerEvent, index: number) => {
    if (disabled) return
    event.preventDefault()
    ;(event.target as HTMLElement).setPointerCapture(event.pointerId)
    setDragging({ order: [...items], index })
  }
  const drag = (event: ReactPointerEvent) => {
    if (!dragging) return
    // The row the pointer is over now; the dragged one moves there.
    const over = rows.current.findIndex((row) => {
      const r = row?.getBoundingClientRect()
      return r !== undefined && event.clientY >= r.top && event.clientY < r.bottom
    })
    if (over < 0 || over === dragging.index) return
    const order = [...dragging.order]
    const [moved] = order.splice(dragging.index, 1)
    order.splice(over, 0, moved)
    setDragging({ order, index: over })
  }
  const end = () => {
    if (!dragging) return
    const changed = dragging.order.some((item, n) => id(item) !== id(items[n]))
    setDragging(null)
    if (changed) onChange(dragging.order)
  }
  const keys = (event: KeyboardEvent, index: number) => {
    if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
      event.preventDefault()
      move(index, index + (event.key === 'ArrowUp' ? -1 : 1))
    }
  }

  return (
    <ul className="grid gap-1.5">
      {shown.map((item, index) => (
        <li
          key={id(item)}
          ref={(row) => {
            rows.current[index] = row
          }}
          className={`flex items-center gap-2 rounded-lg border px-2 py-1.5 ${
            dragging?.index === index ? 'border-primary/60 bg-primary/10' : 'border-border/60 bg-card/40'
          }`}
        >
          <button
            type="button"
            aria-label={`Move ${name(item)}: drag, or use the arrow keys`}
            disabled={disabled}
            className="flex size-8 shrink-0 cursor-grab touch-none items-center justify-center rounded-md text-muted-foreground outline-none ring-ring hover:bg-muted focus-visible:ring-2 active:cursor-grabbing"
            onPointerDown={(event) => start(event, index)}
            onPointerMove={drag}
            onPointerUp={end}
            onPointerCancel={end}
            onKeyDown={(event) => keys(event, index)}
          >
            <GripVerticalIcon className="size-4" />
          </button>
          <div className="min-w-0 flex-1">{render(item)}</div>
          <Button variant="ghost" size="icon-sm" aria-label={`Move ${name(item)} up`} disabled={disabled || index === 0} onClick={() => move(index, index - 1)}>
            <ArrowUpIcon />
          </Button>
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label={`Move ${name(item)} down`}
            disabled={disabled || index === shown.length - 1}
            onClick={() => move(index, index + 1)}
          >
            <ArrowDownIcon />
          </Button>
        </li>
      ))}
    </ul>
  )
}
