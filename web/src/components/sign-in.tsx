import { useQuery, useQueryClient } from '@tanstack/react-query'
import { ExternalLinkIcon, Loader2Icon } from 'lucide-react'
import { useEffect, useState } from 'react'
import { AuthCard } from '@/components/auth-card'
import { Button } from '@/components/ui/button'
import { fetchSessionMe } from '@/hooks/use-streaming'
import { api, type SignInProvider } from '@/lib/api'

/** Sign in with a Plex account: a plex.tv page opens, and AlphaReign waits until it is approved there. */
function PlexButton({ provider }: { provider: SignInProvider }) {
  const client = useQueryClient()
  const [ticket, setTicket] = useState<string | null>(null)
  const [authUrl, setAuthUrl] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)

  useEffect(() => {
    if (!ticket) return
    let stopped = false
    const timer = setInterval(async () => {
      try {
        const answer = await api.plexSignInCheck(ticket)
        if (answer.approved && answer.user && !stopped) {
          clearInterval(timer)
          client.clear()
          await client.fetchQuery({ queryKey: ['me'], queryFn: fetchSessionMe })
        }
      } catch (e) {
        clearInterval(timer)
        if (!stopped) {
          setTicket(null)
          setError(e instanceof Error ? e.message : 'The sign-in did not work.')
        }
      }
    }, 2000)
    return () => {
      stopped = true
      clearInterval(timer)
    }
  }, [ticket, client])

  async function start() {
    setBusy(true)
    setError(null)
    try {
      const { signIn } = await api.plexSignInStart()
      setTicket(signIn.ticket)
      setAuthUrl(signIn.authUrl)
      window.open(signIn.authUrl, '_blank', 'noopener')
    } catch (e) {
      setError(e instanceof Error ? e.message : 'The sign-in could not start.')
    } finally {
      setBusy(false)
    }
  }
  return (
    <div className="grid gap-2">
      <Button type="button" variant="outline" className="w-full" disabled={busy || ticket !== null} onClick={start}>
        {busy || ticket ? <Loader2Icon className="animate-spin" /> : <ExternalLinkIcon />}
        {ticket ? 'Waiting for plex.tv…' : `Sign in with Plex (${provider.name})`}
      </Button>
      {ticket && authUrl && (
        <p role="status" className="text-center text-xs text-muted-foreground">
          Approve the sign-in on the plex.tv page.{' '}
          <a className="underline" href={authUrl} target="_blank" rel="noreferrer">
            Open it again
          </a>
        </p>
      )}
      {error && (
        <p role="alert" className="rounded-md border border-destructive/30 bg-destructive/10 px-3 py-2 text-sm text-destructive">
          {error}
        </p>
      )}
    </div>
  )
}

/** The sign-in page: an AlphaReign account, or an account on one of the media servers. */
export function SignIn({ instanceName }: { instanceName: string }) {
  const client = useQueryClient()
  const providers = useQuery({ queryKey: ['sign-in-providers'], queryFn: api.signInProviders, retry: false })
  // `null` is an AlphaReign account; a number is the Jellyfin server whose account is used.
  const [jellyfin, setJellyfin] = useState<number | null>(null)
  const list = providers.data?.providers ?? []
  const chosen = list.find((p) => p.id === jellyfin)
  const others = list.filter((p) => p.kind === 'plex' || p.id !== jellyfin)

  return (
    <AuthCard
      title="Sign in"
      description={chosen ? `Sign in with your account on ${chosen.name} (Jellyfin).` : `Sign in to ${instanceName}.`}
      submitLabel={chosen ? 'Sign in with Jellyfin' : 'Sign in'}
      usernameLabel={chosen ? 'Jellyfin user name' : undefined}
      onSubmit={async (username, password) => {
        await (chosen ? api.jellyfinSignIn(chosen.id, username, password) : api.login(username, password))
        client.clear()
        await client.fetchQuery({ queryKey: ['me'], queryFn: fetchSessionMe })
      }}
      below={
        (others.length > 0 || chosen) && (
          <div className="mt-5 grid gap-2 border-t border-border/60 pt-5">
            <p className="text-center text-xs text-muted-foreground">Or use an account you already have</p>
            {chosen && (
              <Button type="button" variant="outline" className="w-full" onClick={() => setJellyfin(null)}>
                Sign in with an AlphaReign account
              </Button>
            )}
            {others.map((provider) =>
              provider.kind === 'plex' ? (
                <PlexButton key={provider.id} provider={provider} />
              ) : (
                <Button key={provider.id} type="button" variant="outline" className="w-full" onClick={() => setJellyfin(provider.id)}>
                  Sign in with Jellyfin ({provider.name})
                </Button>
              ),
            )}
          </div>
        )
      }
    />
  )
}
