import { useQuery } from '@tanstack/react-query'

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { useSavePreferences } from '@/hooks/use-preferences'
import { useStreaming } from '@/hooks/use-streaming'
import { api, type User } from '@/lib/api'
import { selectClass } from '@/lib/styles'

/** Which page opens first: what to watch, or the server's page (requests and what it does). */
export function HomeChoiceCard({ user }: { user: User }) {
  const streaming = useStreaming()
  const preferences = useQuery({ queryKey: ['preferences'], queryFn: api.preferences, staleTime: Infinity })
  const save = useSavePreferences()
  if (!streaming) return null
  const current = preferences.data?.preferences.home ?? (user.role === 'admin' ? 'server' : 'watch')
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Home page</CardTitle>
        <CardDescription>The page that opens when you come to AlphaReign.</CardDescription>
      </CardHeader>
      <CardContent>
        <select
          aria-label="Home page"
          className={`${selectClass} w-72`}
          value={current}
          disabled={save.isPending}
          onChange={(e) => save.mutate({ home: e.target.value as 'watch' | 'server' })}
        >
          <option value="watch">What to watch</option>
          <option value="server">Requests and what the server does</option>
        </select>
      </CardContent>
    </Card>
  )
}
