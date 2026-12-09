import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { BellRingIcon, Loader2Icon, PlusIcon, Trash2Icon } from 'lucide-react'
import { useId, useState, type FormEvent } from 'react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { api, type NotificationInput, type NotificationList, type NotificationTarget } from '@/lib/api'
import { selectClass } from '@/lib/styles'

const KIND = {
  discord: { label: 'Discord', hint: 'https://discord.com/api/webhooks/…' },
  ntfy: { label: 'ntfy', hint: 'https://ntfy.sh/your-topic' },
  telegram: { label: 'Telegram', hint: 'https://api.telegram.org/bot<token>/sendMessage?chat_id=<id>' },
  gotify: { label: 'Gotify', hint: 'https://gotify.example.com/message?token=<token>' },
  slack: { label: 'Slack', hint: 'https://hooks.slack.com/services/…' },
  webhook: { label: 'Webhook (JSON)', hint: 'https://example.com/hook' },
} as const

function useChange() {
  const queryClient = useQueryClient()
  return {
    onSuccess: (data: NotificationList) => queryClient.setQueryData(['notifications'], data),
    onError: (error: Error) => {
      toast.error(error.message)
    },
  }
}

function Events({ all, chosen, onChange }: { all: NotificationList['events']; chosen: string[]; onChange: (events: string[]) => void }) {
  return (
    <fieldset className="grid gap-2">
      <legend className="mb-2 text-sm font-medium">Tell me when (none chosen means all)</legend>
      <div className="grid gap-2 sm:grid-cols-2">
        {all.map((event) => (
          <label key={event.key} className="flex items-center gap-2 text-sm">
            <input
              type="checkbox"
              className="size-4 accent-primary"
              checked={chosen.includes(event.key)}
              onChange={(e) => onChange(e.target.checked ? [...chosen, event.key] : chosen.filter((key) => key !== event.key))}
            />
            {event.label}
          </label>
        ))}
      </div>
    </fieldset>
  )
}

function Row({ target, events }: { target: NotificationTarget; events: NotificationList['events'] }) {
  const change = useChange()
  const asInput = (patch: Partial<NotificationInput>): NotificationInput => ({
    name: target.name,
    url: '',
    events: target.events,
    enabled: target.enabled,
    ...patch,
  })
  const update = useMutation({ mutationFn: (patch: Partial<NotificationInput>) => api.updateNotification(target.id, asInput(patch)), ...change })
  const remove = useMutation({ mutationFn: () => api.deleteNotification(target.id), ...change })
  const test = useMutation({
    mutationFn: () => api.testNotification(target.id),
    onSuccess: () => toast.success(`${target.name}: the test message was sent`),
    onError: (error) => toast.error(`${target.name}: ${error.message}`),
  })
  const [open, setOpen] = useState(false)
  return (
    <li className="grid gap-3 py-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0">
          <p className="flex flex-wrap items-center gap-2 font-medium">
            {target.name}
            <Badge variant="outline">{KIND[target.kind].label}</Badge>
          </p>
          <p className="truncate text-xs text-muted-foreground">
            {target.host} · {target.events.length === 0 ? 'every event' : `${target.events.length} ${target.events.length === 1 ? 'event' : 'events'}`}
          </p>
          {target.lastError && <p className="mt-1 text-xs text-destructive">Last message: {target.lastError}</p>}
        </div>
        <div className="flex items-center gap-2">
          <Button variant="outline" size="sm" aria-expanded={open} onClick={() => setOpen(!open)}>
            Events
          </Button>
          <Button variant="outline" size="sm" disabled={test.isPending} onClick={() => test.mutate()}>
            {test.isPending ? <Loader2Icon className="animate-spin" /> : <BellRingIcon />} Test
          </Button>
          <Switch
            aria-label={`Use ${target.name}`}
            checked={target.enabled}
            disabled={update.isPending}
            onCheckedChange={(enabled) => update.mutate({ enabled })}
          />
          <Button variant="ghost" size="icon" aria-label={`Remove ${target.name}`} disabled={remove.isPending} onClick={() => remove.mutate()}>
            <Trash2Icon />
          </Button>
        </div>
      </div>
      {open && (
        <div className="rounded-xl border border-dashed border-border/70 p-4">
          <Events all={events} chosen={target.events} onChange={(next) => update.mutate({ events: next })} />
        </div>
      )}
    </li>
  )
}

function NewNotification({ events, onDone }: { events: NotificationList['events']; onDone: () => void }) {
  const change = useChange()
  const [form, setForm] = useState<NotificationInput>({ name: '', kind: 'discord', url: '', events: [], enabled: true })
  const ids = { name: useId(), kind: useId(), url: useId() }
  const create = useMutation({ mutationFn: () => api.createNotification(form), ...change })
  function submit(event: FormEvent) {
    event.preventDefault()
    create.mutate(undefined, {
      onSuccess: () => {
        toast.success(`Added ${form.name}. Press Test to try it.`)
        onDone()
      },
    })
  }
  const kind = form.kind ?? 'discord'
  return (
    <form onSubmit={submit} className="grid gap-4 rounded-xl border border-dashed border-border/70 p-4">
      <div className="grid gap-4 sm:grid-cols-6">
        <div className="grid gap-1.5 sm:col-span-2">
          <Label htmlFor={ids.kind}>Kind</Label>
          <select id={ids.kind} className={selectClass} value={kind} onChange={(e) => setForm({ ...form, kind: e.target.value as NotificationTarget['kind'] })}>
            {Object.entries(KIND).map(([value, entry]) => (
              <option key={value} value={value}>
                {entry.label}
              </option>
            ))}
          </select>
        </div>
        <div className="grid gap-1.5 sm:col-span-4">
          <Label htmlFor={ids.name}>Name</Label>
          <Input
            id={ids.name}
            required
            maxLength={64}
            placeholder="Family channel"
            value={form.name}
            onChange={(e) => setForm({ ...form, name: e.target.value })}
          />
        </div>
        <div className="grid gap-1.5 sm:col-span-6">
          <Label htmlFor={ids.url}>Address</Label>
          <Input
            id={ids.url}
            required
            type="url"
            autoComplete="off"
            placeholder={KIND[kind].hint}
            value={form.url}
            onChange={(e) => setForm({ ...form, url: e.target.value })}
          />
          <p className="text-xs text-muted-foreground">The address is a secret of its own: who has it can post there. AlphaReign does not show it again.</p>
        </div>
      </div>
      <Events all={events} chosen={form.events} onChange={(next) => setForm({ ...form, events: next })} />
      <div className="flex gap-2">
        <Button type="submit" disabled={create.isPending}>
          {create.isPending && <Loader2Icon className="animate-spin" />} Save
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
      </div>
    </form>
  )
}

/** Where AlphaReign sends a short message when something happens. */
export function NotificationsCard() {
  const list = useQuery({ queryKey: ['notifications'], queryFn: api.notifications })
  const [adding, setAdding] = useState(false)
  const events = list.data?.events ?? []
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Notifications</CardTitle>
        <CardDescription>
          AlphaReign sends a short message when something happens: to a Discord channel, an ntfy topic, or any address that takes JSON.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        {list.isError && <p className="text-sm text-destructive">Could not load the notifications: {list.error.message}</p>}
        {(list.data?.notifications.length ?? 0) > 0 && (
          <ul className="divide-y divide-border/60">
            {list.data?.notifications.map((target) => (
              <Row key={target.id} target={target} events={events} />
            ))}
          </ul>
        )}
        {adding ? (
          <NewNotification events={events} onDone={() => setAdding(false)} />
        ) : (
          <Button variant="outline" className="w-fit" onClick={() => setAdding(true)}>
            <PlusIcon /> Add a notification
          </Button>
        )}
      </CardContent>
    </Card>
  )
}
