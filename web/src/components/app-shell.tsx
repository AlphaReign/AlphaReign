import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  ActivityIcon,
  CirclePlusIcon,
  CompassIcon,
  DownloadIcon,
  EllipsisVerticalIcon,
  HistoryIcon,
  HomeIcon,
  CalendarDaysIcon,
  LibraryIcon,
  LogOutIcon,
  SearchIcon,
  SettingsIcon,
  UserRoundCogIcon,
  UsersRoundIcon,
  type LucideIcon,
} from 'lucide-react'
import { Link, NavLink, Outlet, useLocation } from 'react-router-dom'
import { useActiveDownloadCount } from '@/lib/activity-utils'
import { Logo } from '@/components/logo'
import { SERVER_VERSION_KEY, versionLabel } from '@/lib/version'
import { NoticesBell } from '@/components/notices-bell'
import { PersonAvatar } from '@/components/person-avatar'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Separator } from '@/components/ui/separator'
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarGroupContent,
  SidebarGroupLabel,
  SidebarHeader,
  SidebarInset,
  SidebarMenu,
  SidebarMenuBadge,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarProvider,
  SidebarRail,
  SidebarTrigger,
} from '@/components/ui/sidebar'
import { useStreaming } from '@/hooks/use-streaming'
import { api, type User } from '@/lib/api'
import { broadcastSessionChange } from '@/lib/session-sync'

interface NavItem {
  to: string
  label: string
  icon: LucideIcon
}

const MAIN: NavItem[] = [
  { to: '/', label: 'Home', icon: HomeIcon },
  { to: '/search', label: 'Search', icon: SearchIcon },
  { to: '/discover', label: 'Discover', icon: CompassIcon },
  { to: '/library', label: 'Library', icon: LibraryIcon },
  { to: '/calendar', label: 'Calendar', icon: CalendarDaysIcon },
]

const CHILD: NavItem[] = MAIN.filter((item) => ['/', '/search', '/library'].includes(item.to))

// Only with watching switched on: before that there is nothing in it.
const WATCHED: NavItem = { to: '/history', label: 'Watch history', icon: HistoryIcon }

// What only the admin sees: what AlphaReign is doing, in its own group; Settings sits at the foot of the side bar.
const MANAGE: NavItem[] = [{ to: '/activity', label: 'Activity', icon: ActivityIcon }]
const FOOT: NavItem[] = [{ to: '/settings', label: 'Settings', icon: SettingsIcon }]

function NavGroup({ label, items, badges, className }: { label?: string; items: NavItem[]; badges?: Record<string, number>; className?: string }) {
  const { pathname } = useLocation()
  return (
    <SidebarGroup className={className}>
      {label && <SidebarGroupLabel>{label}</SidebarGroupLabel>}
      <SidebarGroupContent>
        <SidebarMenu>
          {items.map((item) => {
            const active = item.to === '/' ? pathname === '/' : pathname.startsWith(item.to) || (item.to === '/library' && pathname.startsWith('/titles'))
            return (
              <SidebarMenuItem key={item.to}>
                <SidebarMenuButton isActive={active} tooltip={item.label} render={<NavLink to={item.to} />}>
                  <item.icon />
                  <span>{item.label}</span>
                </SidebarMenuButton>
                {badges?.[item.to] ? (
                  <SidebarMenuBadge aria-label={`${badges[item.to]} in progress`} className="bg-primary/20 text-primary">
                    {badges[item.to]}
                  </SidebarMenuBadge>
                ) : null}
              </SidebarMenuItem>
            )
          })}
        </SidebarMenu>
      </SidebarGroupContent>
    </SidebarGroup>
  )
}

/** The version of the server that is running, small under the profile. The live stream says it
 *  again after an update, so it changes without a reload. */
function ServerVersion({ child }: { child?: boolean }) {
  // A child's profile may not ask; the event stream says it anyway.
  const version = useQuery({ queryKey: SERVER_VERSION_KEY, queryFn: api.serverVersion, enabled: !child, staleTime: Infinity, retry: false })
  const label = versionLabel(version.data)
  if (!label) return null
  return <p className="truncate px-2 text-[11px] text-muted-foreground/80 group-data-[collapsible=icon]:hidden">{label}</p>
}

function UserMenu({ user }: { user: User }) {
  const queryClient = useQueryClient()
  const logout = useMutation({
    mutationFn: api.logout,
    onSuccess: () => {
      queryClient.clear()
      broadcastSessionChange()
      window.location.assign('/')
    },
  })
  const name = user.displayName ?? user.username
  const profiles = useQuery({ queryKey: ['profiles'], queryFn: api.profiles, staleTime: 60_000 })
  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <SidebarMenuButton size="lg" className="data-popup-open:bg-sidebar-accent">
            <PersonAvatar person={user} />
            <div className="grid flex-1 text-left text-sm leading-tight">
              <span className="truncate font-medium">{name}</span>
              <span className="truncate text-xs text-muted-foreground">{user.child ? 'Child’s profile' : user.role === 'admin' ? 'Admin' : 'User'}</span>
            </div>
            <EllipsisVerticalIcon className="ml-auto size-4" />
          </SidebarMenuButton>
        }
      />
      <DropdownMenuContent side="top" align="start" className="w-56">
        <DropdownMenuGroup>
          <DropdownMenuLabel>{name}</DropdownMenuLabel>
          {(profiles.data?.profiles.length ?? 0) > 1 && (
            <DropdownMenuItem render={<Link to="/who" />}>
              <UsersRoundIcon /> Who’s watching?
            </DropdownMenuItem>
          )}
          {!user.child && (
            <DropdownMenuItem render={<Link to="/account" />}>
              <UserRoundCogIcon /> My settings
            </DropdownMenuItem>
          )}
        </DropdownMenuGroup>
        <DropdownMenuSeparator />
        <DropdownMenuItem onClick={() => logout.mutate()}>
          <LogOutIcon /> Sign out
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

const TITLES: Record<string, string> = {
  '/': 'Home',
  '/search': 'Search',
  '/discover': 'Discover',
  '/library': 'Library',
  '/titles': 'Library',
  '/calendar': 'Calendar',
  '/activity': 'Activity',
  '/history': 'Watch history',
  '/account': 'My settings',
  '/settings': 'Settings',
}

export function AppShell({ user, instanceName }: { user: User; instanceName: string }) {
  const { pathname } = useLocation()
  const admin = user.role === 'admin'
  const streaming = useStreaming()
  const activeDownloads = useActiveDownloadCount(admin)
  const section = TITLES[pathname] ?? TITLES[`/${pathname.split('/')[1]}`] ?? ''
  return (
    <SidebarProvider>
      <Sidebar collapsible="icon" variant="inset">
        <SidebarHeader>
          <SidebarMenu>
            <SidebarMenuItem>
              <SidebarMenuButton size="lg" render={<NavLink to="/" />}>
                <Logo className="group-data-[collapsible=icon]:h-auto group-data-[collapsible=icon]:w-8" />
                <div className="grid flex-1 text-left leading-tight">
                  <span className="truncate font-semibold tracking-tight">{instanceName}</span>
                  <span className="truncate text-xs text-muted-foreground">Server</span>
                </div>
              </SidebarMenuButton>
            </SidebarMenuItem>
          </SidebarMenu>
        </SidebarHeader>
        <SidebarContent>
          {!user.child && (
            <SidebarGroup>
              <SidebarGroupContent>
                <SidebarMenu>
                  <SidebarMenuItem>
                    <SidebarMenuButton
                      tooltip="Request a title"
                      className="bg-primary text-primary-foreground hover:bg-primary/90 hover:text-primary-foreground active:bg-primary/90 active:text-primary-foreground"
                      render={<Link to="/discover" />}
                    >
                      <CirclePlusIcon />
                      <span>Request a title</span>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                </SidebarMenu>
              </SidebarGroupContent>
            </SidebarGroup>
          )}
          <NavGroup items={user.child ? CHILD : streaming ? [...MAIN, WATCHED] : MAIN} className={user.child ? undefined : '-mt-2'} />
          {admin && <NavGroup label="Manage" items={MANAGE} badges={{ '/activity': activeDownloads }} />}
          {admin && <NavGroup items={FOOT} className="mt-auto" />}
        </SidebarContent>
        <SidebarFooter>
          <SidebarMenu>
            <SidebarMenuItem>
              <UserMenu user={user} />
            </SidebarMenuItem>
          </SidebarMenu>
          <ServerVersion child={user.child} />
        </SidebarFooter>
        <SidebarRail />
      </Sidebar>
      <SidebarInset className="ar-backdrop min-w-0">
        <header className="sticky top-0 z-10 flex h-12 shrink-0 items-center gap-2 rounded-t-xl border-b border-border/50 bg-background/60 px-4 backdrop-blur-xl lg:px-6">
          <SidebarTrigger className="-ml-1" />
          <Separator orientation="vertical" className="mx-1 data-vertical:h-4 data-vertical:self-center" />
          <h1 className="text-base font-medium">{section}</h1>
          <div className="ml-auto flex items-center gap-3">
            {admin && activeDownloads > 0 && (
              <Link to="/activity" className="flex items-center gap-1.5 text-sm text-muted-foreground hover:text-foreground">
                <DownloadIcon className="size-4" /> {activeDownloads} downloading
              </Link>
            )}
            {!user.child && <NoticesBell />}
          </div>
        </header>
        <div className="flex w-full flex-1 flex-col px-4 py-4 md:py-6 lg:px-6">
          <Outlet />
        </div>
      </SidebarInset>
    </SidebarProvider>
  )
}
