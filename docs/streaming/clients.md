# Client families and repositories

Every client follows the contract in `api.md`, plays HLS with fMP4 segments (all the platforms below
play it), and looks like the server's web app: same colours (exported from `web/src/color-schemes.css`
as a shared design-token file), same Geist font, same light and dark modes, same layout of title pages
and rows. The server team publishes the tokens with the contract.

## Can one app serve several devices?

**Apple: yes, one app.** One SwiftUI multiplatform target builds for iPhone, iPad, Mac and Apple TV
(Apple: "Configuring a multiplatform app target"), with a local Swift package for the API client and
models. What differs: focus navigation on Apple TV, windows and menus on the Mac, the player view.
AVPlayer everywhere; it cannot play DTS, TrueHD, ASS or PGS, so the server converts audio and sends
WebVTT or a burned-in picture, unless a second engine (libmpv, LGPL, allowed when linked dynamically)
is added later. One App Store record gives one purchase on all devices. Repo `apple`.

**Android: one repo, two apps.** One Gradle project for phones and tablets, Google TV / Android TV,
Nvidia Shield and Fire TV on Fire OS: modules `core` (API, models), `player` (Media3 ExoPlayer), `mobile`
(Jetpack Compose) and `tv` (Compose for TV), with a Play and an Amazon build flavor. A single APK for both
phone and TV is possible, but phone and TV screens share little; two apps from one repo is what most do.
Repo `android`.
Exception: Amazon's newest Fire TV sticks run Vega OS (Linux, React Native), which cannot run Android
apps. They need their own React Native client **[Q14]**.

**Web family: one repo.** The dedicated web app, the Chromecast receiver, Samsung Tizen and LG webOS can
all be one TypeScript code base with several builds. What differs: remote-control focus navigation, the
player wrapper (hls.js, Samsung AVPlay, webOS video), packaging and store review. Whether the dedicated
web app is the server's own app or a separate hosted one is **[Q11]**. Repo `web-tv` (name to settle).

**Windows and Xbox: one repo, one or two apps [Q13].** Xbox accepts only UWP apps (the Windows App SDK
and WinUI 3 do not run there). Choice: one C# UWP app for both (one app, older UI framework), or WinUI 3
for Windows plus a UWP app for Xbox, sharing a .NET library. Player: MediaPlayerElement; HEVC on PC needs
Microsoft's HEVC extension. Repo `windows`.

**Roku: its own repo.** BrightScript and SceneGraph; shares nothing but the contract. Plays HLS fMP4,
H.264, HEVC, AV1 on newer models, passes AC-3, E-AC-3 and DTS to the receiver, WebVTT subtitles. Repo `roku`.

**PlayStation: not open.** Sony gives tools only to approved partners under NDA; access is a business
step, not a technical one. Plex has a PS5 app; Jellyfin has none **[Q14]**.

## Order

1. `apple` (iPhone, Mac, Apple TV: three of the owner's four devices in one app). Its release is 1.0.0.
2. `windows` (the fourth device).
3. `android` and `roku` (testers' devices).
4. `web-tv` (Chromecast, Samsung, LG), Fire TV on Vega, Xbox, PlayStation if Sony allows.

Client work starts only once the contract is frozen (phase 6 in `README.md`). Each repo gets its own
agent and is created private in the AlphaReign organisation at that time.

## What the server must give the clients

- The contract (`api.md`), frozen and versioned.
- Sign-in for native apps (a device token, or a code shown on the TV and confirmed on a phone) **[Q1]**.
- Design tokens and the screen layouts as reference.
- A test server with test media (generated, not real films) for each client's automated tests.
