# Risks

| Risk | Why it matters | What we do |
|---|---|---|
| Weak NAS CPUs (J4125 class: 4 cores, no AVX2) | Software transcoding there is slow; one 4K transcode can take the whole machine | Quick Sync end to end, measured budget, admission at a cheaper plan, remux first |
| Quick Sync in Docker | Needs `/dev/dri` passed in, the container user in the video group, and an ffmpeg with the Intel driver; the current image has none of these | Change the image and the example compose file; Health shows whether hardware works |
| Gemini Lake tone mapping is fragile (kernel and driver bugs) | HDR to SDR fails or falls back to slow software on the reference NAS | Test at start-up, pick a working path, else offer HDR only to HDR clients |
| AV1 sources on machines without AV1 hardware | Software AV1 decode on a J4125 is slow | Measure on the NAS; mark AV1 files that this server cannot transcode in time |
| Remux cuts from keyframe indexes | Files with broken indexes or variable frame rate | Index built from the packets, not the container's table; fall back to a transcode when the index is bad |
| Disk space | Remux caches are as large as the film; the reference NAS has little free memory for a RAM cache | Cache cap, keep only near the play position for remuxes |
| Busy NAS | Downloads, unpacking and the database share the disk with playback | Playback reads first; pause unpacking while watching (setting) |
| ffmpeg builds and licences | Builds with x264/x265 are GPL; fits GPL-3, but each bundled build must be one we may ship | Use a known GPL-3 build; list its source in the release |
| Contract churn | Fifteen clients follow it; a change late is expensive | Freeze version 1 only after the web player and one native client prototype use it |
| Native sign-in and media tokens | A media URL with a token can be passed on | Short-lived tokens bound to one session and user; revoked at stop |
| Store rules (Apple, Google, Amazon, Roku, Samsung, LG, Microsoft, Sony) | Reviews take time, some need a company (Sony) | Start the account and review steps early for the first client; PlayStation only if Sony allows |
| Browser codec gaps | Firefox has no HEVC; Chrome only with hardware | Profile from the browser itself; H.264 fallback |
| Remote use | A token in a media URL can be passed on | Home network and the owner's own proxy or VPN (decided); tokens per session, ended with it |
| Two branches on one machine | The start-up tests write into a shared temp folder; a newer schema on one branch breaks the other's runs | Seen 2026-12-11; fix belongs on main (a fresh folder per test run) |
