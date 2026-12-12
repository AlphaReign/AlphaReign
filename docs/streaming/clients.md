# Client families, repositories and briefs

Every client follows the contract in `api.md`, plays HLS with fMP4 segments (every platform below
plays it), and looks like the server's web app.

## One app per family?

- **Apple: yes, one app.** One SwiftUI multiplatform target for iPhone, iPad, Mac and Apple TV, with
  a local Swift package for the API client and models. Per platform: focus navigation on Apple TV,
  windows and menus on the Mac, the player view. AVPlayer everywhere; it cannot play DTS, TrueHD, ASS
  or PGS, so the server converts audio and sends WebVTT or a burned-in picture (a second engine such as
  libmpv, LGPL and linked dynamically, can come later). One App Store record covers all four.
- **Android: one repository, two apps.** One Gradle project for phones and tablets, Google TV and
  Android TV, Nvidia Shield and Fire TV on Fire OS: modules `core`, `player` (Media3), `mobile`
  (Compose), `tv` (Compose for TV), with Play and Amazon flavours. Amazon's newest Fire TV sticks run
  Vega OS, which runs no Android apps: they get their own React Native client.
- **Web family: one repository for the TV packages.** The dedicated web app is the server's own app
  (decided), built so its web part also ships on its own (`web-player.md`). The Chromecast receiver,
  Samsung (Tizen) and LG (webOS) packages reuse that standalone build with a remote-control focus layer
  and their own player wrapper.
- **Windows and Xbox: one repository.** WinUI 3 for Windows now (decided); a UWP app for Xbox later,
  sharing a .NET library.
- **Roku:** its own repository, BrightScript and SceneGraph.
- **PlayStation:** parked; Sony gives tools only to approved partners.

## Repositories to create (when the owner says go)

Private in the AlphaReign organisation; one folder under `~/work/alphareign/`, one agent each
(`alphareign-<folder>`).

| Repository | Covers | Language and framework | Group |
|---|---|---|---|
| `apple` | iPhone, iPad, Mac, Apple TV | Swift 6, SwiftUI (one multiplatform target), AVKit | 1 (its release is 1.0.0) |
| `windows` | Windows PC now; Xbox later | C#, .NET, WinUI 3 / Windows App SDK; UWP for Xbox later | 1 |
| `android` | Phones, tablets, Google TV / Android TV, Nvidia Shield, Fire TV on Fire OS | Kotlin, Jetpack Compose, Compose for TV, Media3 | 2 |
| `roku` | Roku players and Roku TVs | BrightScript, SceneGraph | 2 |
| `web-tv` | Chromecast receiver, Samsung Tizen, LG webOS | TypeScript, React (the server's standalone web build), Cast receiver framework | 3 |
| `firetv-vega` | Fire TV on Vega OS | React Native, TypeScript, Vega SDK | 3 |

## Where the server's look is defined

A client matches these, not a picture of them:

- `web/src/index.css`: the theme (Tailwind 4 `@theme`), radius (0.8rem base, scaled sizes), the
  font (Geist Variable), light and dark.
- `web/src/color-schemes.css`: 26 colour schemes, each with light and dark values, as CSS variables in
  OKLCH (background, foreground, card, primary, muted, accent, border, ring, sidebar, chart colours).
  `web/src/lib/color-schemes.ts` lists them; the person's choice is saved on their account
  (`/api/v1/auth/preferences`), so a client shows the same colours as the web app.
- `web/src/components/ui/`: the components (shadcn, style "base-nova" on Base UI): button, card,
  badge, sheet, sidebar, dropdown menu, switch, tooltip, avatar, skeleton. Icons: Lucide.
- Dark is the default.
- `docs/streaming/design-tokens.json` holds all of it for clients: the 26 schemes, light and dark,
  every colour resolved to sRGB hex (and OKLCH), the radii in rem and points, the font, the default
  scheme (zinc) and mode (dark). A Swift, Kotlin, C# or BrightScript client reads it instead of
  copying values. Made by `tools/design-tokens` (`cargo run --manifest-path
  tools/design-tokens/Cargo.toml -- .`; `-- . --check` fails when it is out of date). **Built.**

## Brief for every client agent

- **Goal:** a native app that plays AlphaReign's titles as smoothly as the web player, looks like the
  web app, and follows `docs/streaming/api.md` (contract version 1, frozen once this first app has used it).
- **First version:** sign in (device token, phase 6 on the server; until then an API key in a debug
  build), the watch-first home (Continue watching, Recently added, libraries), a title page,
  play with resume, audio and subtitle choice, progress reports, the info view (method and reasons).
- **Capability profile:** from what the platform says it decodes, not a fixed list (AVFoundation,
  MediaCodecList, Windows media capabilities, Roku `CanDecodeVideo`/`CanDecodeAudio`).
- **Test media:** never real films. `tools/bench` in the server repository makes test files
  (`ar-bench media`) and starts a scratch server with them (`ar-bench alphareign-up`).
- **Measure** first picture, seek time and stalls the same way as `tools/bench` does for the browser,
  and report them.
- **Rules:** the platform's native language and current UI framework; no AI or model named in code,
  commits or files; plain, short English; commit in small steps; ask before anything outside the
  repository.
- **Ask, do not assume:** list questions for the owner before building what the brief leaves open
  (store accounts, names, icons, minimum OS versions).

### `apple`

One Xcode project, one SwiftUI multiplatform app target (iOS, iPadOS, macOS, tvOS) and a local Swift
package `AlphaReignKit` (API client, models, the capability profile, image cache). AVPlayer with
`AVPlayerViewController` (iOS, tvOS) and `AVPlayerView` (macOS). Audio tracks through
`AVMediaSelectionGroup` (the master playlist's renditions). Picture in Picture, AirPlay, Now Playing
info. Top Shelf on Apple TV later. Minimum OS versions are a question for the owner. Release 1.0.0.

Minimum versions (the owner agreed 2026-12-11 to the proposal; the owner's devices are on the newest or the
previous major version, so a floor at the previous major leaves none of them out): iOS, iPadOS, tvOS
and macOS 26, the versions of the year before 1.0.0. Not to be raised above the previous major
version without saying which of the owner's devices it would leave out. Reasons: one SwiftUI and AVKit generation to build and test against (the
26 releases brought the new look the app follows, and the newest SwiftUI APIs for tvOS focus and
windows on macOS); Swift 6 strict concurrency without fallbacks; most active Apple devices run the
newest or the previous version. Cost: owners of devices that stopped at 18 cannot install it; which
Apple TV, iPhone and Mac models those are is to be checked against Apple's lists before it is
settled. Going down to 18 later is possible; going up after release is not kind to users.

### `windows`

WinUI 3 (Windows App SDK) app in C#, with a .NET class library for the API client and models that the
later Xbox (UWP) app shares. `MediaPlayerElement` with `AdaptiveMediaSource` for HLS. HEVC on PC needs
Microsoft's HEVC extension: the capability profile asks, and the server converts when it is missing.

### `android`

Gradle project: `core` (API, models, profile from MediaCodecList), `player` (Media3 ExoPlayer, HLS),
`mobile` (Jetpack Compose, Material 3), `tv` (Compose for TV); flavours `play` and `amazon`. Leanback
launcher entry for the TV app; 64-bit and 16 KB page support for Google TV.

### `roku`

SceneGraph app: a Video node playing the HLS URL; audio through `availableAudioTracks`; WebVTT
subtitles. The profile from `roDeviceInfo` (`CanDecodeVideo`, `CanDecodeAudio`). Testers use Roku's
beta channels.

### `web-tv`

Packages the server's standalone web build: a remote-control focus layer, Samsung AVPlay or HTML5
video on Tizen, HTML5 video on webOS, and a Cast receiver (Cast receiver framework, HLS fMP4). The
senders (the Cast button) live in each client app.

### `firetv-vega`

React Native app for Vega OS, sharing TypeScript API code with the web app where it can.
