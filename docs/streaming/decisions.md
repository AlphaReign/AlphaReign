# Decisions

The owner's answers to the fifteen design questions, 2026-12-11. Earlier decisions: 0.2.0 is
streaming with the web player in the server, 1.0.0 comes with the first client app; ffmpeg first,
behind our own interface, later a Rust engine; every client looks like the server's web app; native
technology on each platform.

1. **Remote use:** the home network, plus the owner's own reverse proxy or VPN. No relay service.
2. **Who may watch what:** an admin can limit a user to some libraries, in 0.2.0. Default: all
   libraries.
3. **ffmpeg:** the Docker image carries jellyfin-ffmpeg; the plain programs use an ffmpeg beside them
   or on the system, and the Health page says what is missing. Our own build later. The example Docker
   file passes the graphics device by default.
4. **Home page:** a watch-first home for all users (Continue watching, Next up, Recently added, rows per
   library). An admin chooses their own home in the account settings.
5. **Subtitles:** the web player draws ASS and PGS itself; burned into the picture only as a fallback.
6. **Watched:** playing past 90 percent counts as watched, also for delete-after-watching. Sending
   watched marks to Plex and Jellyfin comes in a later version. No sync of positions.
7. **Limits:** set automatically from what the server can measurably handle; an admin can set numbers.
   On a weak server, unpacking waits while someone watches; downloads go on.
8. **Quality:** original quality at home; at most 8 Mb/s outside the home by default. An admin can set
   the outside limit per user, also to no limit.
9. **Stream cache:** in the data folder, 10 GB; both can be changed.
10. **Music:** later.
11. **The dedicated web app** is the server's own web app. Its code is built so the same web part can
    also be cut out and shipped as a bundle of its own that points at a server.
12. **Rust engine:** starts right after 0.2.0 with the remux path; decoding and encoding later.
13. **Windows and Xbox:** WinUI 3 for Windows now; Xbox (UWP) later, from the same repository.
14. **Fire TV on Vega OS:** its own repository, in the last group. **PlayStation:** parked.
15. **Later features:** seek-bar pictures in 0.2.x, skip intro after that; offline downloads and
    watching together after 1.0.0.
