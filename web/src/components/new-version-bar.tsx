import { RefreshCwIcon } from 'lucide-react'
import { useEffect, useState } from 'react'
import { Button } from '@/components/ui/button'
import { NEW_VERSION_EVENT } from '@/lib/version'

/** A bar at the top when AlphaReign was updated under this page, with a way to load the new one. */
export function NewVersionBar() {
  const [version, setVersion] = useState<string | null>(null)
  useEffect(() => {
    const seen = (event: Event) => setVersion(String((event as CustomEvent<string>).detail))
    window.addEventListener(NEW_VERSION_EVENT, seen)
    return () => window.removeEventListener(NEW_VERSION_EVENT, seen)
  }, [])
  if (version === null) return null
  return (
    <div
      role="status"
      className="fixed inset-x-0 top-0 z-50 flex items-center justify-center gap-3 bg-primary px-4 py-2 text-sm text-primary-foreground shadow-lg"
    >
      <span>AlphaReign was updated to {version}. Reload to use it.</span>
      <Button size="sm" variant="secondary" onClick={() => window.location.reload()}>
        <RefreshCwIcon /> Reload
      </Button>
    </div>
  )
}
