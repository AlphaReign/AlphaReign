import { QueryClient, QueryClientProvider, useQuery, useQueryClient } from '@tanstack/react-query'
import { Loader2Icon } from 'lucide-react'
import { ThemeProvider } from 'next-themes'
import { Component, type ErrorInfo, lazy, type ReactNode, Suspense, useEffect, useRef } from 'react'
import { BrowserRouter, Navigate, Route, Routes } from 'react-router-dom'
import { AppShell } from '@/components/app-shell'
import { AuthCard } from '@/components/auth-card'
import { NewVersionBar } from '@/components/new-version-bar'
import { SignIn } from '@/components/sign-in'
import { Button } from '@/components/ui/button'
import { Toaster } from '@/components/ui/sonner'
import { TooltipProvider } from '@/components/ui/tooltip'
import { useLiveEvents } from '@/hooks/use-live-events'
import { usePreferencesSync } from '@/hooks/use-preferences'
import { fetchSessionMe, useStreaming } from '@/hooks/use-streaming'
import { ApiError, api, type User } from '@/lib/api'
import { sessionIdentity, shouldPurgeSessionCache, subscribeSessionChange } from '@/lib/session-sync'
import { ChildLibraryPage, ChildTitlePage } from '@/pages/child'
import { HomePage } from '@/pages/home'
import { LibraryPage } from '@/pages/library'
import { SearchPage } from '@/pages/search'
import { WatchHomePage } from '@/pages/watch-home'
import { WhoPage } from '@/pages/who'

// The player and hls.js load only when someone presses Play.
const WatchPage = lazy(() => import('@/pages/watch').then((m) => ({ default: m.WatchPage })))
// Secondary and admin pages load on demand to keep the initial bundle small.
const AccountPage = lazy(() => import('@/pages/account').then((m) => ({ default: m.AccountPage })))
const ActivityPage = lazy(() => import('@/pages/activity').then((m) => ({ default: m.ActivityPage })))
const CalendarPage = lazy(() => import('@/pages/calendar').then((m) => ({ default: m.CalendarPage })))
const CollectionPage = lazy(() => import('@/pages/collection').then((m) => ({ default: m.CollectionPage })))
const DiscoverPage = lazy(() => import('@/pages/discover').then((m) => ({ default: m.DiscoverPage })))
const DiscoverTitlePage = lazy(() => import('@/pages/discover-title').then((m) => ({ default: m.DiscoverTitlePage })))
const HistoryPage = lazy(() => import('@/pages/history').then((m) => ({ default: m.HistoryPage })))
const PersonPage = lazy(() => import('@/pages/person').then((m) => ({ default: m.PersonPage })))
const SettingsPage = lazy(() => import('@/pages/settings').then((m) => ({ default: m.SettingsPage })))
const TitlePage = lazy(() => import('@/pages/title').then((m) => ({ default: m.TitlePage })))
const WelcomePage = lazy(() => import('@/pages/welcome').then((m) => ({ default: m.WelcomePage })))

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: 10_000,
      retry: (count, error) => !(error instanceof ApiError && error.status < 500) && count < 2,
    },
  },
})

function FullPage({ children }: { children: ReactNode }) {
  return <div className="ar-backdrop flex min-h-svh items-center justify-center bg-background p-6 text-center">{children}</div>
}

const pageFallback = <Loader2Icon className="m-auto mt-24 size-6 animate-spin text-muted-foreground" aria-label="Loading" />

function lazyRoute(element: ReactNode) {
  return <Suspense fallback={pageFallback}>{element}</Suspense>
}

class ErrorBoundary extends Component<{ children: ReactNode }, { error: Error | null }> {
  state: { error: Error | null } = { error: null }

  static getDerivedStateFromError(error: Error) {
    return { error }
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error('Unhandled render error:', error, info.componentStack)
  }

  render() {
    if (this.state.error) {
      return (
        <FullPage>
          <div className="max-w-md space-y-4">
            <h1 className="text-xl font-semibold">Something went wrong</h1>
            <p className="text-sm text-muted-foreground">{this.state.error.message || 'An unexpected error occurred while displaying this page.'}</p>
            <div className="flex justify-center gap-2">
              <Button onClick={() => window.location.reload()}>Reload</Button>
              <Button variant="outline" onClick={() => window.location.assign('/')}>
                Home
              </Button>
            </div>
          </div>
        </FullPage>
      )
    }
    return this.props.children
  }
}

/** Decides between first-run setup, sign-in and the app. */
function Gate() {
  const client = useQueryClient()
  const setup = useQuery({ queryKey: ['setup'], queryFn: api.setupStatus })
  const me = useQuery({
    queryKey: ['me'],
    queryFn: fetchSessionMe,
    enabled: setup.data?.needsSetup === false,
  })
  const user = me.data?.user ?? null
  const identity = sessionIdentity(user)
  const previousIdentity = useRef<string | null>(null)
  useEffect(() => {
    if (shouldPurgeSessionCache(previousIdentity.current, identity)) {
      client.removeQueries({
        predicate: (query) => query.queryKey[0] !== 'me' && query.queryKey[0] !== 'setup',
      })
    }
    previousIdentity.current = identity
  }, [identity, client])

  useEffect(() => subscribeSessionChange(() => window.location.assign('/')), [])

  useLiveEvents(user !== null)
  usePreferencesSync(user !== null)

  const instanceName = setup.data?.instanceName ?? 'AlphaReign'
  useEffect(() => {
    document.title = instanceName
  }, [instanceName])

  if (setup.isError || me.isError) {
    return (
      <FullPage>
        <div>
          <h1 className="text-xl font-semibold">AlphaReign cannot be reached</h1>
          <p className="mt-2 text-sm text-muted-foreground">{(setup.error ?? me.error)?.message} Check that the server is running, then reload.</p>
        </div>
      </FullPage>
    )
  }
  if (setup.isPending || (setup.data.needsSetup === false && me.isPending)) {
    return (
      <FullPage>
        <Loader2Icon className="size-6 animate-spin text-muted-foreground" aria-label="Loading" />
      </FullPage>
    )
  }

  if (setup.data.needsSetup) {
    return (
      <AuthCard
        wizardStep={0}
        title="Create the admin account"
        description="This account manages everything. The next steps set up your media folder, downloads and playback."
        submitLabel="Create account"
        passwordHint="At least 10 characters."
        newPassword
        onSubmit={async (username, password) => {
          await api.setup(username, password)
          await client.invalidateQueries({ queryKey: ['me'] })
          await client.invalidateQueries({ queryKey: ['setup'] })
        }}
      />
    )
  }

  if (!user) {
    return <SignIn instanceName={instanceName} />
  }

  const watch = (
    <Route
      path="watch/:itemId"
      element={
        <Suspense fallback={<Loader2Icon className="m-auto mt-24 size-8 animate-spin" />}>
          <WatchPage />
        </Suspense>
      }
    />
  )
  // A child's profile has pages of its own; the server refuses the rest.
  if (user.child) {
    return (
      <ErrorBoundary>
        <Routes>
          {watch}
          <Route path="who" element={<WhoPage />} />
          <Route element={<AppShell user={user} instanceName={instanceName} />}>
            <Route index element={<WatchHomePage user={user} />} />
            <Route path="search" element={<SearchPage child />} />
            <Route path="library" element={<ChildLibraryPage />} />
            <Route path="titles/:id" element={<ChildTitlePage />} />
            <Route path="*" element={<Navigate to="/" replace />} />
          </Route>
        </Routes>
      </ErrorBoundary>
    )
  }

  const admin = user.role === 'admin'
  return (
    <ErrorBoundary>
      <Routes>
        <Route path="who" element={<WhoPage />} />
        {admin && <Route path="welcome" element={lazyRoute(<WelcomePage user={user} />)} />}
        {watch}
        <Route element={<AppShell user={user} instanceName={instanceName} />}>
          <Route index element={<Home user={user} admin={admin} />} />
          <Route path="search" element={<SearchPage child={false} />} />
          <Route path="discover" element={lazyRoute(<DiscoverPage isAdmin={admin} />)} />
          <Route path="discover/:kind/:tmdbId" element={lazyRoute(<DiscoverTitlePage isAdmin={admin} />)} />
          <Route path="people/:id" element={lazyRoute(<PersonPage />)} />
          <Route path="collections/:id" element={lazyRoute(<CollectionPage />)} />
          <Route path="library" element={<LibraryPage isAdmin={admin} />} />
          <Route path="calendar" element={lazyRoute(<CalendarPage />)} />
          <Route path="history" element={lazyRoute(<HistoryPage isAdmin={admin} />)} />
          <Route path="account" element={lazyRoute(<AccountPage user={user} />)} />
          <Route path="titles/:id" element={lazyRoute(<TitlePage user={user} />)} />
          <Route path="activity" element={admin ? lazyRoute(<ActivityPage />) : <Navigate to="/" replace />} />
          <Route path="settings" element={admin ? lazyRoute(<SettingsPage user={user} />) : <Navigate to="/" replace />} />
          <Route path="*" element={<Navigate to="/" replace />} />
        </Route>
      </Routes>
    </ErrorBoundary>
  )
}

/** The first page: watch-first for users, the server's page for admins, unless the person chose
 * otherwise in their account. Without watching switched on, the server's page for everyone. */
function Home({ user, admin }: { user: User; admin: boolean }) {
  const streaming = useStreaming()
  const preferences = useQuery({ queryKey: ['preferences'], queryFn: api.preferences, staleTime: Infinity })
  if (streaming && preferences.isPending) {
    return <Loader2Icon className="m-auto mt-24 size-6 animate-spin text-muted-foreground" aria-label="Loading" />
  }
  const choice = preferences.data?.preferences.home ?? (admin ? 'server' : 'watch')
  if (streaming && choice === 'watch') return <WatchHomePage user={user} />
  return admin ? <FirstRun user={user} /> : <HomePage user={user} />
}

function FirstRun({ user }: { user: User }) {
  const settings = useQuery({ queryKey: ['settings'], queryFn: api.settings })
  const home = useQuery({ queryKey: ['home'], queryFn: () => api.home() })
  if (settings.data && home.data) {
    const done = settings.data.settings.some((s) => s.key === 'general.onboarding_done' && s.value === true)
    const setup = home.data.setup
    const inUse = setup.library && setup.indexer && (setup.usenetServer || setup.metadata)
    if (!done && !inUse) return <Navigate to="/welcome" replace />
  }
  return <HomePage user={user} />
}

export default function App() {
  return (
    <ThemeProvider attribute="class" defaultTheme="dark" enableSystem disableTransitionOnChange>
      <QueryClientProvider client={queryClient}>
        <TooltipProvider>
          <BrowserRouter>
            <Gate />
          </BrowserRouter>
          <Toaster position="bottom-right" />
          <NewVersionBar />
        </TooltipProvider>
      </QueryClientProvider>
    </ThemeProvider>
  )
}
