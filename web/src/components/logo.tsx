import { cn } from '@/lib/utils'

// The files are square with the mark in the middle; the box has the shape of the mark alone,
// so the empty rows above and below it are cut off. White goes on a dark page, black on a light one.
export function Logo({ className }: { className?: string }) {
  return (
    <span className={cn('flex aspect-[396/306] h-8 shrink-0 items-center justify-center', className)} aria-hidden>
      <img src="/logo-black.svg" alt="" className="size-full object-cover dark:hidden" />
      <img src="/logo-white.svg" alt="" className="hidden size-full object-cover dark:block" />
    </span>
  )
}
