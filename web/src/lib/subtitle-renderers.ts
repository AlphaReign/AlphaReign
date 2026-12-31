// Styled (ASS) and picture (PGS) subtitles drawn over the video by the page itself, so the server
// does not have to burn them into the picture. Each renderer is loaded only when such a track is
// chosen: ASS with JASSUB (libass in WebAssembly), PGS with libpgs.

import pgsWorkerUrl from 'libpgs/dist/libpgs.worker.js?url'

/** Draw the subtitle file at `url` over `video`. Gives a function that takes it away again. */
export async function drawSubtitles(video: HTMLVideoElement, kind: 'ass' | 'pgs', url: string, fonts?: string[]): Promise<() => void> {
  if (kind === 'ass') {
    const { default: JASSUB } = await import('jassub')
    const options: ConstructorParameters<typeof JASSUB>[0] = {
      video,
      subUrl: url,
      // Server extracts MKV font attachments into `session.urls.fonts`; avoid prompting for local fonts.
      queryFonts: false,
      ...(fonts && fonts.length > 0 ? { fonts } : {}),
    }
    const renderer = new JASSUB(options)
    const parent = video.parentElement
    const observer =
      parent && typeof ResizeObserver !== 'undefined'
        ? new ResizeObserver(() => {
            void renderer.ready.then(() => renderer.resize()).catch(() => {})
          })
        : null
    if (observer && parent) observer.observe(parent)
    return () => {
      observer?.disconnect()
      void renderer.destroy()
    }
  }
  const { PgsRenderer } = await import('libpgs')
  const renderer = new PgsRenderer({ video, subUrl: url, workerUrl: pgsWorkerUrl })
  return () => renderer.dispose()
}
