import { QueryClient, QueryClientProvider, useQuery, useQueryClient } from '@tanstack/react-query'
import { Loader2Icon } from 'lucide-react'
import { ThemeProvider } from 'next-themes'
import { lazy, Suspense, useEffect } from 'react'
import { BrowserRouter, Navigate, Route, Routes } from 'react-router-dom'
import { AppShell } from '@/components/app-shell'
import { AuthCard } from '@/components/auth-card'
import { SignIn } from '@/components/sign-in'
import { Toaster } from '@/components/ui/sonner'
import { NewVersionBar } from '@/components/new-version-bar'
import { TooltipProvider } from '@/components/ui/tooltip'
import { useLiveEvents } from '@/hooks/use-live-events'
import { usePreferencesSync } from '@/hooks/use-preferences'
import { fetchSessionMe, useStreaming } from '@/hooks/use-streaming'
import { ApiError, api, type User } from '@/lib/api'
import { AccountPage } from '@/pages/account'
import { ActivityPage } from '@/pages/activity'
import { HistoryPage } from '@/pages/history'
import { HomePage } from '@/pages/home'
import { DiscoverPage } from '@/pages/discover'
import { DiscoverTitlePage } from '@/pages/discover-title'
import { PersonPage } from '@/pages/person'
import { CollectionPage } from '@/pages/collection'
import { LibraryPage } from '@/pages/library'
import { CalendarPage } from '@/pages/calendar'
import { TitlePage } from '@/pages/title'
import { SettingsPage } from '@/pages/settings'
import { WelcomePage } from '@/pages/welcome'
import { ChildLibraryPage, ChildTitlePage } from '@/pages/child'
import { WatchHomePage } from '@/pages/watch-home'
import { WhoPage } from '@/pages/who'

// The player and hls.js load only when someone presses Play.
const WatchPage = lazy(() => import('@/pages/watch').then((m) => ({ default: m.WatchPage })))

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: 10_000,
      retry: (count, error) => !(error instanceof ApiError && error.status < 500) && count < 2,
    },
  },
})

function FullPage({ children }: { children: React.ReactNode }) {
  return <div className="ar-backdrop flex min-h-svh items-center justify-center bg-background p-6 text-center">{children}</div>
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
      <Routes>
        {watch}
        <Route path="who" element={<WhoPage />} />
        <Route element={<AppShell user={user} instanceName={instanceName} />}>
          <Route index element={<WatchHomePage user={user} />} />
          <Route path="library" element={<ChildLibraryPage />} />
          <Route path="titles/:id" element={<ChildTitlePage />} />
          <Route path="*" element={<Navigate to="/" replace />} />
        </Route>
      </Routes>
    )
  }

  const admin = user.role === 'admin'
  return (
    <Routes>
      <Route path="who" element={<WhoPage />} />
      {admin && <Route path="welcome" element={<WelcomePage user={user} />} />}
      {watch}
      <Route element={<AppShell user={user} instanceName={instanceName} />}>
        <Route index element={<Home user={user} admin={admin} />} />
        <Route path="discover" element={<DiscoverPage isAdmin={admin} />} />
        <Route path="discover/:kind/:tmdbId" element={<DiscoverTitlePage isAdmin={admin} />} />
        <Route path="people/:id" element={<PersonPage />} />
        <Route path="collections/:id" element={<CollectionPage />} />
        <Route path="library" element={<LibraryPage isAdmin={admin} />} />
        <Route path="calendar" element={<CalendarPage />} />
        <Route path="history" element={<HistoryPage isAdmin={admin} />} />
        <Route path="account" element={<AccountPage user={user} />} />
        <Route path="titles/:id" element={<TitlePage user={user} />} />
        <Route path="activity" element={admin ? <ActivityPage /> : <Navigate to="/" replace />} />
        <Route path="settings" element={admin ? <SettingsPage user={user} /> : <Navigate to="/" replace />} />
        <Route path="*" element={<Navigate to="/" replace />} />
      </Route>
    </Routes>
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
