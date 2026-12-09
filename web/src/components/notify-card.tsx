import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Loader2Icon, SendIcon } from 'lucide-react'
import { useId, useState, type FormEvent } from 'react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { api, type NotifyKind } from '@/lib/api'
import { selectClass } from '@/lib/styles'

const PLACEHOLDER: Record<NotifyKind, string> = {
  ntfy: 'https://ntfy.sh/a-topic-only-you-know',
  discord: 'https://discord.com/api/webhooks/…',
  telegram: 'https://api.telegram.org/bot<token>/sendMessage?chat_id=<id>',
  gotify: 'https://gotify.example.com/message?token=<token>',
  slack: 'https://hooks.slack.com/services/…',
  webhook: 'https://example.com/hook',
}

/** Where AlphaReign sends a person's own messages as well as showing them under the bell. */
export function NotifyCard() {
  const queryClient = useQueryClient()
  const saved = useQuery({ queryKey: ['notify-address'], queryFn: api.notifyAddress })
  const [kind, setKind] = useState<NotifyKind>('ntfy')
  const [url, setUrl] = useState('')
  const [kindId, urlId] = [useId(), useId()]
  const save = useMutation({
    mutationFn: (address: string) => api.setNotifyAddress(kind, address),
    onSuccess: (answer) => {
      toast.success(answer.host ? 'Saved' : 'Removed')
      setUrl('')
      void queryClient.invalidateQueries({ queryKey: ['notify-address'] })
    },
    onError: (error) => toast.error(error.message),
  })
  const test = useMutation({
    mutationFn: api.testNotifyAddress,
    onSuccess: () => toast.success('A test message was sent'),
    onError: (error) => toast.error(error.message),
  })
  const submit = (event: FormEvent) => {
    event.preventDefault()
    if (url.trim() !== '') save.mutate(url.trim())
  }
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Messages for you</CardTitle>
        <CardDescription>
          AlphaReign tells you under the bell when a request of yours is allowed or turned down, and when a title you asked for is ready. Give an address here to get
          the same messages on your phone.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        {saved.data?.host && (
          <div className="flex flex-wrap items-center gap-2 text-sm">
            <span>
              Sent to <span className="font-medium">{saved.data.host}</span> ({saved.data.kind}).
            </span>
            <Button variant="outline" size="sm" disabled={test.isPending} onClick={() => test.mutate()}>
              {test.isPending ? <Loader2Icon className="animate-spin" /> : <SendIcon />} Send a test
            </Button>
            <Button variant="ghost" size="sm" disabled={save.isPending} onClick={() => save.mutate('')}>
              Remove
            </Button>
          </div>
        )}
        <form className="grid gap-3 sm:grid-cols-[10rem_1fr_auto] sm:items-end" onSubmit={submit}>
          <div className="grid gap-2">
            <Label htmlFor={kindId}>Service</Label>
            <select id={kindId} className={selectClass} value={kind} onChange={(e) => setKind(e.target.value as NotifyKind)}>
              <option value="ntfy">ntfy</option>
              <option value="discord">Discord</option>
              <option value="telegram">Telegram</option>
              <option value="gotify">Gotify</option>
              <option value="slack">Slack</option>
              <option value="webhook">Other address</option>
            </select>
          </div>
          <div className="grid gap-2">
            <Label htmlFor={urlId}>{saved.data?.host ? 'New address' : 'Address'}</Label>
            <Input id={urlId} type="url" placeholder={PLACEHOLDER[kind]} value={url} onChange={(e) => setUrl(e.target.value)} autoComplete="off" />
          </div>
          <Button type="submit" disabled={save.isPending || url.trim() === ''}>
            {save.isPending && <Loader2Icon className="animate-spin" />} Save
          </Button>
        </form>
      </CardContent>
    </Card>
  )
}
