import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { BellIcon } from 'lucide-react'
import { useNavigate } from 'react-router-dom'
import { Button } from '@/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { api } from '@/lib/api'
import { formatRelative } from '@/lib/format'

/** What AlphaReign has to tell the person who is signed in: a request was allowed, a title is ready. */
export function NoticesBell() {
  const queryClient = useQueryClient()
  const navigate = useNavigate()
  const notices = useQuery({ queryKey: ['notices'], queryFn: api.notices, refetchInterval: 60_000 })
  const read = useMutation({
    mutationFn: api.readNotices,
    onSuccess: () => void queryClient.invalidateQueries({ queryKey: ['notices'] }),
  })
  const unread = notices.data?.unread ?? 0
  const list = notices.data?.notices ?? []
  return (
    <DropdownMenu
      onOpenChange={(open) => {
        // Closing the list is having read it.
        if (!open && unread > 0) read.mutate()
      }}
    >
      <DropdownMenuTrigger
        render={
          <Button variant="ghost" size="icon-sm" className="relative" aria-label={unread > 0 ? `${unread} new messages` : 'Messages'}>
            <BellIcon />
            {unread > 0 && (
              <span className="absolute -right-0.5 -top-0.5 flex min-w-4 items-center justify-center rounded-full bg-primary px-1 text-[10px] font-semibold leading-4 text-primary-foreground">
                {unread > 9 ? '9+' : unread}
              </span>
            )}
          </Button>
        }
      />
      <DropdownMenuContent align="end" className="w-80 max-w-[calc(100vw-2rem)]">
        <DropdownMenuGroup>
          <DropdownMenuLabel>Messages for you</DropdownMenuLabel>
          {list.length === 0 && (
            <p className="px-2 py-3 text-sm text-muted-foreground">Nothing yet. AlphaReign tells you here when something you asked for is ready.</p>
          )}
          {list.map((notice) => (
            <DropdownMenuItem
              key={notice.id}
              className="flex-col items-start gap-0.5 whitespace-normal"
              onClick={() => {
                if (notice.titleId) navigate(`/titles/${notice.titleId}`)
              }}
            >
              <span className={notice.read ? 'text-muted-foreground' : 'font-medium'}>{notice.message}</span>
              <span className="text-xs text-muted-foreground">{formatRelative(notice.at)}</span>
            </DropdownMenuItem>
          ))}
        </DropdownMenuGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}
