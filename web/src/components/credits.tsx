/** Where the names, pictures and episode lists come from, with the notice TMDB asks for. */
export function Credits({ className }: { className?: string }) {
  const link = 'underline underline-offset-2 hover:text-foreground'
  return (
    <p className={`text-xs leading-relaxed text-muted-foreground ${className ?? ''}`}>
      Movies, series and pictures come from{' '}
      <a className={link} href="https://www.themoviedb.org" target="_blank" rel="noreferrer">
        TMDB
      </a>
      . AlphaReign uses the TMDB API but is not endorsed or certified by TMDB. Anime data comes from{' '}
      <a className={link} href="https://anidb.net" target="_blank" rel="noreferrer">
        AniDB
      </a>
      , and music from{' '}
      <a className={link} href="https://musicbrainz.org" target="_blank" rel="noreferrer">
        MusicBrainz
      </a>
      .
    </p>
  )
}
