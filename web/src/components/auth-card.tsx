import { useState, type FormEvent, type ReactNode } from 'react'
import { Loader2Icon } from 'lucide-react'
import { Logo } from '@/components/logo'
import { WizardFrame } from '@/components/wizard-frame'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'

interface Props {
  title: string
  description: ReactNode
  submitLabel: string
  passwordHint?: string
  newPassword?: boolean
  onSubmit: (username: string, password: string) => Promise<void>
  /** Shown above the card in place of the logo: the steps of the first-run guide. */
  /** Shown as this step of the first-run guide, in its frame. */
  wizardStep?: number
  /** Shown under the form inside the card: other ways to sign in. */
  below?: ReactNode
  /** Label of the user name field, when the account is somewhere else. */
  usernameLabel?: string
}

/** The centred card used by the sign-in page and the first-run setup page. */
export function AuthCard({ title, description, submitLabel, passwordHint, newPassword, onSubmit, wizardStep, below, usernameLabel }: Props) {
  const [username, setUsername] = useState('')
  const [password, setPassword] = useState('')
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)

  async function submit(event: FormEvent) {
    event.preventDefault()
    setBusy(true)
    setError(null)
    try {
      await onSubmit(username, password)
    } catch (e) {
      setError(e instanceof Error ? e.message : 'Something went wrong.')
    } finally {
      setBusy(false)
    }
  }

  const card = (
    <>
      <Card className="border-border/60 bg-card/70 shadow-2xl shadow-black/20 backdrop-blur-xl">
        <CardHeader>
          <CardTitle className="text-xl">{title}</CardTitle>
          <CardDescription>{description}</CardDescription>
        </CardHeader>
        <CardContent>
          <form onSubmit={submit} className="grid gap-4">
            <div className="grid gap-2">
              <Label htmlFor="username">{usernameLabel ?? 'User name'}</Label>
              <Input id="username" name="username" autoComplete="username" autoFocus required value={username} onChange={(e) => setUsername(e.target.value)} />
            </div>
            <div className="grid gap-2">
              <Label htmlFor="password">Password</Label>
              <Input
                id="password"
                name="password"
                type="password"
                autoComplete={newPassword ? 'new-password' : 'current-password'}
                required
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                aria-describedby={passwordHint ? 'password-hint' : undefined}
              />
              {passwordHint && (
                <p id="password-hint" className="text-xs text-muted-foreground">
                  {passwordHint}
                </p>
              )}
            </div>
            {error && (
              <p role="alert" className="rounded-md border border-destructive/30 bg-destructive/10 px-3 py-2 text-sm text-destructive">
                {error}
              </p>
            )}
            <Button type="submit" disabled={busy} className="mt-1 w-full">
              {busy && <Loader2Icon className="animate-spin" />}
              {submitLabel}
            </Button>
          </form>
          {below}
        </CardContent>
      </Card>
      <p className="mt-6 text-center text-xs text-muted-foreground">Your whole media stack, in one app.</p>
    </>
  )
  // As the first step of the first-run guide the card stands in the guide's frame.
  if (wizardStep !== undefined) {
    return (
      <main className="ar-backdrop min-h-svh bg-background px-4 py-10">
        <WizardFrame step={wizardStep}>
          <div>{card}</div>
        </WizardFrame>
      </main>
    )
  }
  return (
    <main className="ar-backdrop flex min-h-svh items-center justify-center bg-background p-4">
      <div className="w-full max-w-sm">
        <div className="mb-6 flex items-center justify-center gap-3">
          <Logo className="h-10" />
          <span className="text-2xl font-semibold tracking-tight">AlphaReign</span>
        </div>
        {card}
      </div>
    </main>
  )
}
