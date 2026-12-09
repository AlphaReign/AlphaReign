import { useMutation } from '@tanstack/react-query'
import { CheckCircle2Icon, Loader2Icon, PlugZapIcon, XCircleIcon } from 'lucide-react'
import { useState } from 'react'
import { Button } from '@/components/ui/button'
import { api } from '@/lib/api'

/** Asks TMDB whether it takes the key: the one typed here, or the saved one when none is typed. */
export function TmdbTest({ apiKey }: { apiKey?: string }) {
  // The answer, with the key it was asked for: it is not shown for another key.
  const [answer, setAnswer] = useState<{ key?: string; ok: boolean; message: string } | null>(null)
  const test = useMutation({
    mutationFn: () => api.testTmdb(apiKey),
    onSuccess: ({ message }) => setAnswer({ key: apiKey, ok: true, message }),
    onError: (error) => setAnswer({ key: apiKey, ok: false, message: error.message }),
  })
  const result = answer && answer.key === apiKey ? answer : null
  return (
    <div className="mt-2 flex flex-wrap items-center gap-3">
      <Button type="button" variant="outline" className="w-fit" disabled={test.isPending} onClick={() => test.mutate()}>
        {test.isPending ? <Loader2Icon className="animate-spin" /> : <PlugZapIcon />} Test
      </Button>
      {result && (
        <p role="status" className={`flex items-center gap-1.5 text-sm ${result.ok ? 'text-emerald-600 dark:text-emerald-400' : 'text-destructive'}`}>
          {result.ok ? <CheckCircle2Icon className="size-4" /> : <XCircleIcon className="size-4" />}
          {result.message}
        </p>
      )}
    </div>
  )
}
