import { ArrowLeftIcon, SearchXIcon } from 'lucide-react'
import { Link, Navigate, useNavigate, useParams } from 'react-router-dom'
import { Poster } from '@/components/media'
import { EmptyState } from '@/components/page'
import { RequestButton } from '@/components/request-button'
import { SaveForLater } from '@/components/save-for-later'
import { TitleFacts, TitleMore } from '@/components/title-extras'
import { useTitleDetail } from '@/lib/title-utils'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { imageUrl, type MediaKind } from '@/lib/api'

const KINDS: MediaKind[] = ['movie', 'series', 'anime']

/** The page of a movie or a series that is not in the catalogue yet. */
export function DiscoverTitlePage({ isAdmin }: { isAdmin: boolean }) {
  const params = useParams()
  const navigate = useNavigate()
  const kind = KINDS.find((option) => option === params.kind)
  const tmdbId = Number(params.tmdbId)
  const query = useTitleDetail(kind ?? 'movie', kind && Number.isInteger(tmdbId) ? tmdbId : null)

  if (!kind) return <Navigate to="/discover" replace />
  if (query.isPending) {
    return (
      <div className="grid gap-8 md:grid-cols-[14rem_1fr]">
        <Skeleton className="aspect-[2/3] w-full max-w-56 rounded-xl" />
        <div className="grid content-start gap-3">
          <Skeleton className="h-10 w-2/3" />
          <Skeleton className="h-4 w-1/3" />
          <Skeleton className="h-24 w-full" />
        </div>
      </div>
    )
  }
  if (query.isError) {
    return (
      <EmptyState icon={SearchXIcon} title="This page could not be loaded">
        {query.error.message}
      </EmptyState>
    )
  }
  const detail = query.data
  const t = detail.title
  // A title that is in the catalogue has its own page, with its files and settings.
  if (t.titleId) return <Navigate to={`/titles/${t.titleId}`} replace />
  const backdrop = imageUrl(detail.backdropPath, 'w1280')
  const length =
    kind === 'movie'
      ? detail.runtime
        ? `${detail.runtime} min`
        : null
      : detail.seasons
        ? `${detail.seasons} ${detail.seasons === 1 ? 'season' : 'seasons'}`
        : null

  return (
    <article className="relative isolate">
      {backdrop && (
        <div className="pointer-events-none absolute -inset-x-4 -top-4 -z-10 h-96 overflow-hidden md:-top-6 lg:-inset-x-6" aria-hidden>
          <img src={backdrop} alt="" className="size-full object-cover opacity-25" />
          <div className="absolute inset-0 bg-gradient-to-b from-background/20 via-background/70 to-background" />
        </div>
      )}
      <Button variant="ghost" size="sm" className="-ml-2 mb-6" onClick={() => navigate(-1)}>
        <ArrowLeftIcon /> Back
      </Button>
      <div className="grid gap-8 md:grid-cols-[14rem_1fr]">
        <Poster path={t.posterPath} name={t.name} className="max-w-36 shadow-2xl shadow-black/40 md:max-w-56" />
        <div className="min-w-0">
          <h1 className="text-3xl font-semibold tracking-tight sm:text-4xl">{t.name}</h1>
          <p className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-muted-foreground">
            {t.year && <span>{t.year}</span>}
            {length && <span>{length}</span>}
            {detail.status && <span>{detail.status}</span>}
            {t.rating ? <span>{t.rating.toFixed(1)} of 10 at TMDB</span> : null}
          </p>
          {detail.tagline && <p className="mt-3 text-sm italic text-muted-foreground">{detail.tagline}</p>}

          <div className="mt-6 rounded-xl border border-border/60 bg-card/60 p-4 backdrop-blur">
            <p className="mb-3 text-sm text-muted-foreground">
              Not in the catalogue yet. {isAdmin ? 'Request it, or add it first to change its settings.' : 'Request it and AlphaReign fetches it.'}
            </p>
            <div className="flex flex-wrap items-center gap-2">
              <div className="w-full max-w-sm">
                <RequestButton result={t} isAdmin={isAdmin} />
              </div>
              <SaveForLater result={t} />
            </div>
          </div>

          {t.overview && <p className="mt-6 max-w-3xl text-pretty leading-relaxed text-muted-foreground">{t.overview}</p>}
          <TitleFacts detail={detail} />
        </div>
      </div>
      <TitleMore detail={detail} />
      <p className="mt-10 text-xs text-muted-foreground">
        Looking for something else?{' '}
        <Link to="/discover" className="text-primary underline-offset-4 hover:underline">
          Back to Discover
        </Link>
      </p>
    </article>
  )
}
