import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Loader2Icon, UploadIcon, XIcon } from 'lucide-react'
import { useRef } from 'react'
import { toast } from 'sonner'

import { PersonAvatar } from '@/components/person-avatar'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { api, avatarUrl, type User } from '@/lib/api'
import { forUpload } from '@/lib/avatar-upload'

/** A person chooses their picture: one of the ready-made ones, or their own. */
export function AvatarCard({ user }: { user: User }) {
  const queryClient = useQueryClient()
  const file = useRef<HTMLInputElement>(null)
  const ready = useQuery({ queryKey: ['avatars-ready'], queryFn: api.readyAvatars, staleTime: Infinity })
  const save = useMutation({
    mutationFn: async (choice: File | string | null) => {
      if (choice === null) return api.clearAvatar()
      if (typeof choice === 'string') return api.setReadyAvatar(choice)
      return api.uploadAvatar(await forUpload(choice))
    },
    onSuccess: ({ avatar }) => {
      toast.success(avatar ? 'Your picture is changed' : 'Your picture is removed')
      for (const queryKey of [['me'], ['users'], ['profiles']]) void queryClient.invalidateQueries({ queryKey })
    },
    onError: (error) => toast.error(error.message),
  })
  return (
    <Card className="bg-card/60 backdrop-blur">
      <CardHeader>
        <CardTitle>Picture</CardTitle>
        <CardDescription>Shown beside your name here and in the apps. From a photo only the middle square is kept, and not where it was taken.</CardDescription>
      </CardHeader>
      <CardContent className="grid gap-5">
        <div className="flex flex-wrap items-center gap-3">
          <PersonAvatar person={user} className="size-16 text-xl" />
          <input
            ref={file}
            type="file"
            accept="image/*"
            className="hidden"
            aria-label="Choose a picture"
            onChange={(event) => {
              const chosen = event.target.files?.[0]
              // The same file can be chosen again.
              event.target.value = ''
              if (chosen) save.mutate(chosen)
            }}
          />
          <Button variant="outline" size="sm" disabled={save.isPending} onClick={() => file.current?.click()}>
            {save.isPending ? <Loader2Icon className="animate-spin" /> : <UploadIcon />} Upload a picture
          </Button>
          {user.avatar && (
            <Button variant="ghost" size="sm" disabled={save.isPending} onClick={() => save.mutate(null)}>
              <XIcon /> Remove
            </Button>
          )}
        </div>
        <div role="group" aria-label="Ready-made pictures" className="grid grid-cols-[repeat(auto-fill,minmax(3.5rem,1fr))] gap-2 sm:max-w-xl">
          {(ready.data?.avatars ?? []).map((avatar) => (
            <button
              key={avatar.id}
              type="button"
              aria-label={avatar.id}
              aria-pressed={user.avatar?.id === avatar.id}
              disabled={save.isPending}
              onClick={() => save.mutate(avatar.id)}
              className="overflow-hidden rounded-xl ring-offset-2 ring-offset-background transition outline-none hover:opacity-85 focus-visible:ring-2 focus-visible:ring-ring aria-pressed:ring-2 aria-pressed:ring-primary"
            >
              <img src={avatarUrl(avatar)} alt="" className="aspect-square w-full" />
            </button>
          ))}
        </div>
      </CardContent>
    </Card>
  )
}
