# Questions for the owner

Most important first. Each says what it changes and what is recommended. Already decided (not asked
again): versions 0.2.0 and 1.0.0, ffmpeg first behind our own interface, tests on the Mac first,
repositories and folders, device order, same design as the server, the language rule.

1. **Watching from outside the home.** Is 0.2.0 for the home network only, or also over the internet?
   Changes: sign-in for native apps, media tokens, HTTPS, bitrate limits for remote viewers, and
   whether AlphaReign needs a relay service of its own (as Plex has). Recommended: home network plus
   the owner's own reverse proxy or VPN in 0.2.0; no relay service; remote limits as settings.

2. **Who may watch what.** Today every signed-in user can see every library. Should an admin be able to
   limit a user to some libraries (for example children)? Changes: a new permission table and checks on
   every title, search and stream. Recommended: yes, in 0.2.0, default "all libraries", because
   streaming makes the files themselves reachable.

3. **Which ffmpeg ships.** The installed ffmpeg on the Mac cannot burn ASS subtitles or tone-map with
   zscale; the Docker image's ffmpeg cannot use Quick Sync. Recommended: the Docker image carries
   jellyfin-ffmpeg (GPL-3, ready-made with Quick Sync, VAAPI, NVENC, libass and zimg); the plain programs
   use an ffmpeg beside them or on PATH, with Health saying what is missing; our own build later. Also:
   may the example Docker compose file pass the GPU (`/dev/dri`) by default?

4. **The home page.** "Like Plex when you go to the server": should everyone land on a watch-first home
   (Continue watching, Next up, Recently added, rows per library), with today's pages one click away?
   And the admin too, or keep the admin's current home? Recommended: watch-first for all users, the
   admin's home a choice in their account settings.

5. **Subtitles.** Draw ASS (styled anime subtitles) and PGS (Blu-ray picture subtitles) in the web
   player itself, which adds about 1 MB loaded only when needed, instead of burning them into the
   picture (which turns a free remux into a full transcode)? Recommended: yes; burn-in only as a
   fallback.

6. **Watch progress and other servers.** AlphaReign will keep its own resume position and mark an item
   watched near the end (90 percent). Should that count for delete-after-watching like a watch on Plex
   or Jellyfin? Should AlphaReign also send watched marks and positions to the linked Plex and Jellyfin
   servers, and take positions from them? Recommended: yes for delete-after-watching; sending watched
   marks back in a later version; no position sync.

7. **Limits and priority.** Default limits for streams per user and transcodes per server, and should
   playback pause unpacking and slow downloads while someone is watching? Recommended: limits
   "automatic" from the measured budget, admin can set numbers; unpacking waits while someone watches on
   a server the budget calls weak, downloads keep going.

8. **Default quality.** Recommended: original quality on the home network; 8 Mb/s at most for remote
   viewers (if question 1 allows remote); viewers can lower it in the player; admins can cap per user.

9. **Disk for the stream cache.** Where (data folder, or a separate folder such as an SSD) and how
   large? Recommended: the data folder, 10 GB, a setting to move and resize it.

10. **Music.** Is music streaming part of 0.2.0, or video only? Recommended: video only in 0.2.0;
    music (simpler: direct play and audio transcode) in a later 0.x.

11. **The "dedicated web app".** Is it the server's own web app (served by each AlphaReign server), or a
    separate hosted site that signs in to any server? Recommended: the server's own app; a hosted site
    only if remote access through AlphaReign is wanted later.

12. **The Rust engine.** Start it right after 0.2.0 with the remux path (copy video, cut segments
    straight from the source file, no ffmpeg process), which is the most used path and the one where
    ffmpeg's restarts hurt most? Or only once transcoding needs it? Recommended: remux in Rust right after
    0.2.0, decode and encode later.

13. **Windows and Xbox.** Xbox accepts only UWP apps. One UWP app for both (older UI framework), or
    WinUI 3 for Windows (newest) plus a separate UWP app for Xbox later, sharing a .NET library?
    Recommended: WinUI 3 for Windows now, Xbox later from the same repo.

14. **Fire TV on Vega OS and PlayStation.** Amazon's newest Fire TV sticks do not run Android apps; their
    native framework is React Native (TypeScript). Accept React Native there as "native", in its own
    repo? PlayStation needs a company and Sony's approval as a partner: should anyone approach Sony, or
    is PlayStation parked until then? Recommended: Vega as its own repo in the last group; PlayStation
    parked.

15. **Later features: when?** Downloads for offline viewing in the apps, seek previews (thumbnails on the
    seek bar), skip intro and credits, watching together. Recommended: seek previews in 0.2.x; skip
    intro after; offline downloads and watching together after 1.0.0.
