<!--
  Brand: KruxSYS palette and marks, see docs/brand.md.
  Note for maintainers: the Plexdio logo currently served on kruxsys.com
  (assets/img/plexdio/logo-128.*.webp) is still the old amber icon. The current logo is
  assets/brand/plexdio.svg; the site asset should be replaced with a render of it.
-->
<p align="center">
  <img src="assets/brand/plexdio.svg" width="96" height="96" alt="Plexdio logo">
</p>

<h1 align="center">Plexdio</h1>

<p align="center">
  <a href="https://kruxsys.com/"><img src="assets/brand/kruxsys.svg" width="20" height="20" alt="" align="absmiddle"></a>
  &nbsp;by <a href="https://kruxsys.com/"><b>KruxSYS</b></a>
</p>

<p align="center"><b>A small, native music player for Plex — Windows, Linux and Android.</b></p>

<p align="center">
  <a href="https://kruxsys.com/projects/plexdio/"><img src="https://img.shields.io/badge/status-in%20development-ffb547?style=flat-square&labelColor=0c1016" alt="Status: in development"></a>
  <a href="https://kruxsys.com/projects/plexdio/"><img src="https://img.shields.io/badge/project%20page-kruxsys.com-22d3ee?style=flat-square&labelColor=0c1016" alt="Project page on kruxsys.com"></a>
  <a href="https://kruxsys.com/"><img src="https://img.shields.io/badge/by-KruxSYS-22d3ee?style=flat-square&labelColor=0c1016" alt="KruxSYS"></a>
  <a href="https://plexdio.kruxsys.com/download"><img src="https://img.shields.io/badge/download-plexdio.kruxsys.com-22d3ee?style=flat-square&labelColor=0c1016" alt="Download from plexdio.kruxsys.com"></a>
  <a href="https://plexdio.kruxsys.com/changelog"><img src="https://img.shields.io/badge/version-0.1.0-2a3442?style=flat-square&labelColor=0c1016" alt="Version 0.1.0"></a>
  <img src="https://img.shields.io/badge/Windows%2010%20%2F%2011-x64-2a3442?style=flat-square&labelColor=0c1016" alt="Windows 10 and 11, x64">
  <img src="https://img.shields.io/badge/Linux-x64%20tarball-2a3442?style=flat-square&labelColor=0c1016" alt="Linux x64 tarball">
  <img src="https://img.shields.io/badge/Android-8.0%2B%20APK-2a3442?style=flat-square&labelColor=0c1016" alt="Android 8.0 and later, APK">
</p>

<p align="center">
  <a href="https://plexdio.kruxsys.com">Website</a> ·
  <a href="https://plexdio.kruxsys.com/download">Download</a> ·
  <a href="https://plexdio.kruxsys.com/docs">Docs</a> ·
  <a href="https://kruxsys.com/projects/plexdio/">Project page</a> ·
  <a href="https://kruxsys.com/">kruxsys.com</a> ·
  <a href="https://github.com/KruxSYS/plexdio">Source</a>
</p>

Plexdio is a small, native music player for Plex, a lean alternative to Plexamp. One Rust codebase
builds for three platforms: on **Windows 10/11 x64** it is one self-contained exe (about 25 MB, most
of it Ride's beat-tracking model) with no runtime and no Electron, shipped as an **installer** and a
**portable zip**; on **Linux x86_64** it is a tarball (glibc 2.30 or newer, X11 or Wayland); and on
**Android 8.0+** it is a signed APK with a **touch-first layout**. Packages are on
[plexdio.kruxsys.com](https://plexdio.kruxsys.com/download). The Windows build keeps itself up to
date; the Linux and Android builds are updated by replacing the package.

*Formerly **Plexify**, then briefly **PlexDio**. Settings, the library cache, the saved sign-in and the start-with-Windows
entry carry over automatically on first start.*

> **Status: in development.** Plexdio has been tested against its own mock Plex server under
> Wine and on a Windows 11 VM. It has never talked to a real Plex server or plex.tv. Cast is
> experimental. Real audio output has not been checked: there is no audio device in Wine or the
> test VM. See [Status](#status) for the details.

![Home](docs/home.png)

| Album | Artist |
|---|---|
| ![Album page with the playing track and the hover play button](docs/album.png) | ![Artist page with Popular songs and Discography](docs/artist.png) |
| **Radio** | **Search** |
| ![Song radio page](docs/radio.png) | ![Search with the Top result and its play button](docs/search.png) |
| **Settings** | **About** |
| ![Settings with the equaliser](docs/settings.png) | ![Settings, About: version, links and the KruxSYS credit](docs/about.png) |

Sign-in and mini-player:

| | |
|---|---|
| ![Sign-in screen with the Plexdio logo and the KruxSYS credit](docs/login.png) | ![Mini-player](docs/mini.png) |

Now playing visualiser (`V`, `F11` for full screen):

![Now playing page with the Tunnel visualiser and the song overlay](docs/now-playing.png)

Its nine retro looks, inspired by the Xbox dashboard, Windows Media Player and the PlayStation's
Sound Scope:

![The nine visualiser looks: Scope, Rings, Dashboard, Ambient, Kaleido, Polygon, Terrain, Tunnel and Cloud](docs/visualiser-looks.png)

**Ride**, an Audiosurf-style game on the song that is playing (`G` on the Now playing page; see
[Ride](#ride-the-game)):

![Riding a song: the road, notes to catch and a catch burst over the Rings visualiser](docs/ride.png)

## What it does

- **Sign in** with the Plex PIN flow: the code is shown in the app, the browser opens the
  plex.tv page, and the token is stored in the Windows Credential Manager (DPAPI-encrypted
  file as a fallback). On Linux and Android it is a file only your user can read (mode 0600),
  in the config folder or the app's private storage respectively.
- **Pick a server and library**: every connection of a server is raced and ranked
  (local > remote > relay), dead connections are skipped, the choice is remembered. The
  sidebar shows the open library and server and switches between them.
- **Offline-first library**: a per-server SQLite cache with a full and a delta sync
  (`updatedAt>>=`/`addedAt>>=` plus a count-check sweep). The UI opens the cached library
  immediately, even with the server unreachable.
- **Browsing**: Home (recently added, **Made for you** mixes, playlists), Artists / Albums /
  Tracks / Genres, artist/album/playlist pages, virtualised lists that stay smooth with
  100 000 tracks. Artist pages scroll as one page: Popular, Discography, **Fans also like**
  (similar artists from the server's related hubs, or genre matches from your library) and
  the artist's bio; album pages show the album's description.
- **Made for you**: Most played, Recently played, Your favourites, Rediscover, Forgotten
  favourites, New additions, Deep cuts, and mixes for your top genres and decades. Each opens
  as its own page, like a playlist.
- **Library sorting and filters**: sort by name, artist, year, date added, plays or rating
  (reversible); filter chips for Unplayed, Downloaded, rating, decade and genre; an A–Z jump bar
  for name order. The choices are remembered.
- **Playlist editing**: create, rename and delete playlists; *Add to playlist* from any song's
  right-click menu, the selection, or an album/mix/playlist page (with a prompt for songs
  already in it); remove songs and drag them into a new order. Smart playlists stay read-only.
- **Playlists on this device**: a new playlist can live on this device instead of the Plex server,
  and mix Plex and YouTube Music songs in one order. It is edited like any other, also offline,
  and nothing is written to Plex or YouTube. See [Playlists on this device](#playlists-on-this-device).
- **Multi-select**: click, `Ctrl`+click, `Shift`+click and `Ctrl+A` in any song list; a bar and
  the right-click menu play, queue, add to a playlist or remove the selection.
- **Instant search**: in-memory, diacritic-folding prefix/substring search over artists,
  albums, songs, playlists and genres with a **Top result**, plus a server `/hubs/search`
  supplement. `Ctrl+F`; `↑`/`↓` move through the results, `Enter` opens (or plays) and
  `Shift+Enter` adds to the queue.
- **Lyrics**: a side panel with the server's lyrics (sidecar `.lrc`/`.txt`, or LyricFind with
  Plex Pass). Time-synced lyrics follow the song, centred on the current line; click a line to
  jump there. Lyrics are cached, so they also show offline.
- **Track info**: format, bitrate, sample rate/bit depth, channels, size, file path, plays,
  dates and ReplayGain, and for the playing song how it plays (original or converted, and any
  resampling).
- **Downloads for offline listening**: keep albums, playlists, mixes or single songs on this
  computer in original quality (Opus as 320 kbps MP3, which the player can decode). Downloaded
  playlists follow changes on the server. Downloaded songs play without a connection; plays made
  offline are reported once the server is back. Optional: download only on the home network.
  Downloads of a library that is later deleted on the Plex server stay on disk: to remove them,
  close Plexdio and delete the server's folder in `%LOCALAPPDATA%\Plexdio\offline` (portable:
  `Data\cache\offline`) or, on Linux, `~/.cache/Plexdio/offline`; what you still keep from its other
  libraries is downloaded again. On Android the folder is private to the app: only clearing the
  app's storage removes it, and that deletes the playlists on this device too.
- **Cast** (experimental): play on other Plex players on your account or server (Plexamp, Plex
  apps), several at once if you like. The now-playing bar shows and controls what they play;
  *This computer* takes the music back where they were.
- **Playback**: gapless and crossfade (0–12 s), ReplayGain/loudness normalisation, a
  **10-band equaliser** with presets, seek, volume, mute, prefetch and an on-disk audio
  cache. Codecs are decoded in-process with Symphonia (MP3, FLAC, AAC/M4A, ALAC, Vorbis,
  WAV); anything else — and Opus — goes through the server's universal transcoder. A dropped
  connection mid-song reconnects and resumes the download where it stopped (HTTP `Range`).
- **Now-playing bar**: Spotify-style three columns that fit any window width. Click the
  cover, title or album to open the album, the artist to open the artist. In track lists, a
  single click on the hover play icon plays the song (double-click a row still works).
- **Queue**: add next / add to queue, drag reorder, remove, clear, shuffle (weighted by rating
  and play count, artist-spread) and repeat off/all/one. The queue, track and position
  resume on the next start.
- **Radio and autoplay**: start a station from a track, artist or album; it opens on its own
  **Radio page** listing the station's tracks ("With A, B, C and more"). Sources: sonic
  `nearest` when the server offers it, else same artist/genre from the cache. When the queue
  runs out, autoplay picks up from the last track.
- **Reporting**: `/:/timeline` while playing (every 10 s and on state changes), `/:/scrobble`
  at 90 %, and star ratings through `/:/rate`. **Silent play** (Settings → Playback) sends
  neither, so nothing you play shows up in the server's history, play counts or Now Playing;
  Plexdio's own play counts (Most played, shuffle weights) still update.
- **Discord Rich Presence** (optional): your Discord status shows "Listening to Plexdio" with
  the song, artist, album cover and a progress bar while music plays; pausing clears it. See
  [Discord setup](#discord-setup).
- **Visualiser** (optional): spectrum bars or a waveform behind the player controls and along
  the mini-player, from the audio actually being heard.
- **Now playing visualiser**: a full-window (or full-screen, `F11`) page with nine retro looks in
  the style of the original Xbox dashboard, Windows Media Player 7–10, the PlayStation's Sound
  Scope and the console light synths: Scope, Rings, Dashboard, Ambient, Kaleido, Polygon,
  Terrain, Tunnel and Cloud. Low-resolution feedback effects and simple 3D, reacting to bass,
  mid, treble and beats; they change by themselves on a beat (or with `↑`/`↓`). The song's cover
  and title fade in on track changes, Xbox style. On pause the picture fades out (the Dashboard
  into a starfield) and drawing stops. Open it with the bar's visualiser button or `V`; `A`
  toggles the automatic changes, a double-click or `F11` toggles full screen, `Esc` leaves.
  Settings → Now playing visualiser picks the look, change interval, resolution, sharp or smooth pixels,
  dithering and frame rate. The picture is scaled straight into the window, so full screen costs
  about a quarter of one CPU core.
- **Ride**: an Audiosurf-style game on the song that is playing, built from the song itself and
  played over the visualiser. See [Ride](#ride-the-game).
- **Zoom**: 80–150 % (`Ctrl+=`, `Ctrl+−`, `Ctrl+0`, or Settings), remembered.
- **Windows integration**: an exe with the KruxSYS version information, a themed title bar (drag, double-click to maximise, resize from any
  edge, live redraw while resizing), tray icon with menu, minimise/close to tray, media keys
  (`RegisterHotKey`, plus the System Media Transport Controls media overlay with metadata,
  status and seek timeline), start with Windows, a compact always-on-top mini-player (no
  title bar; drag it anywhere), windows that come back on screen by themselves when a
  resolution change, an unplugged monitor or waking from sleep strands them, and keyboard
  shortcuts (`Space`, arrows, `Ctrl+←/→`,
  `Ctrl+↑/↓`, `Ctrl+M`, `Ctrl+F`).
- **Touch-first layout** on Android (and `--touch` anywhere): bottom navigation, a mini bar and a
  Now Playing sheet, 64 dp rows, 48 dp targets, ⋮ action sheets, long-press multi-select and
  swipe-down sheets; a navigation rail and wider grids in landscape and on tablets. See
  [Touch layout](#touch-layout).
- **Android background playback**: a media session in a foreground service keeps the music going
  with the screen off and in other apps, with a notification, lock-screen and headset controls,
  audio-focus and headphone-unplug handling.
- **Settings**, as cards of rows with switches: streaming quality (original or a bitrate cap
  via the transcoder), crossfade, normalisation, autoplay, silent play, the equaliser, window behaviour,
  Discord, zoom, visualiser, downloads, image and audio cache sizes with usage and clear
  buttons, account/sign-out, and **About** (version and build, links to the project page and
  the source). Two columns on wide windows, one on narrow ones.
- **YouTube Music (optional, off by default)**: a tab next to your library, drawn in Plexdio's
  own layout. Its songs play in the same queue as Plex songs and can be added to Plex playlists.
  See [YouTube Music](#youtube-music-optional).
- **Look**: the KruxSYS style, with dark navy panels, thin blue-grey lines, a cyan accent and
  square corners. [docs/brand.md](docs/brand.md) lists every colour, where it comes from and
  the contrast checks; `tools/make_icons.py` renders the icons from
  [`assets/brand/plexdio.svg`](assets/brand/plexdio.svg).

### Equaliser

Ten peaking filters (31 Hz – 16 kHz, one octave apart, ±12 dB) on the final mix, with presets
(Flat, Bass boost/reducer, Treble boost, Vocal, Rock, Pop, Jazz, Classical, Electronic,
Loudness). The editor draws the filters' real combined frequency response; drag a handle to
change a band, double-click it to reset it. Changes are heard immediately and saved when you
let go. To avoid clipping, the mix is pre-cut by half of the largest boost, then limited.
With the equaliser off or flat it is bypassed completely (bit-exact output).

### Discord setup

Plexdio can show what you are listening to on your Discord profile ("Listening to Plexdio",
with the song, artist, album and a progress bar). Discord needs an *application* for that,
which you create once for free; it takes about two minutes.

1. Open the [Discord Developer Portal](https://discord.com/developers/applications) and sign in
   with your Discord account.
2. Click **New Application**, name it **Plexdio** (this name is what your status shows after
   "Listening to"), accept the terms and click **Create**.
3. On the **General Information** page, click **Copy** under **Application ID**.
4. *Optional, for the Plexdio logo:* open **Rich Presence → Art Assets**, click
   **Add Image(s)**, upload [`assets/discord-icon.png`](assets/discord-icon.png) (or any square
   image of at least 512×512), set its name to `plexdio` exactly, and click **Save Changes**.
   New images can take a few minutes to show up. The logo appears as a small badge on the
   album cover, or on its own when no cover is found.
5. In Plexdio open **Settings → Discord**, paste the ID into **Application ID**, and switch on
   **Show what I'm listening to**.
6. Keep the Discord desktop app running and play a song; your status appears within a few
   seconds. Pausing or stopping clears it.

If nothing shows up, check that *Discord → User Settings → Activity Privacy → Share your
detected activities with others* is on, and that you use the desktop app (the browser version
cannot see other apps).

**Album covers.** Discord can only show pictures from the public internet, and your Plex
artwork lives on your own server behind your Plex token, which Plexdio never shares. So the
cover is looked up by artist and album name on [Deezer](https://www.deezer.com) and, if that
finds nothing, Apple's iTunes Search; only an exact artist and album match is used, so you see
the logo rather than a wrong cover. This sends the artist and album names (nothing else) to
those services; turn off **Settings → Discord → Album covers** to keep them local.

The setting is off by default because it shares your listening activity. Plexdio talks to the
Discord desktop app over its local IPC pipe, retries every 15 s while Discord is closed, and
stays within Discord's rate limit (5 updates per 20 s). For a build with a built-in ID, put
it into `CLIENT_ID` in `crates/plexdio/src/discord.rs`; `PLEXDIO_DISCORD_CLIENT_ID` also
works for testing. An ID entered in Settings always wins.

## Ride (the game)

Ride turns the song that is playing into a road, in the spirit of Audiosurf. Press `G` (or the
**Ride** button) on the Now playing page at any point in a song: the music never stops, the road
is ready in about a second, and the ride carries on from song to song until you stop it.

![Four moments of a ride: a curved hold ahead, riding a hold, catching notes, and a loud part with a wide view and streaks](docs/ride-moments.png)

### How to play

- **Steer** with the mouse (its position across the view) or `←`/`→`. The cursor hides over the
  game only.
- **Catch** the coloured blocks in the five lanes. Hot colours (red, yellow) are worth more than
  cool ones (blue, violet). A run of catches builds a **combo**: ×2 at 10, ×3 at 25, ×4 at 50.
- **Avoid** the grey blocks: they cost points and break the combo.
- **Hold notes** are glowing ribbons. Catch the head and stay on the ribbon to earn points as you
  go, plus a bonus at the end. Some ribbons **curve** into the next lanes, following the music;
  follow them. Leaving a hold early breaks it but keeps your combo.
- You can't fail: every ride goes to the end of the song. Each song ends with a results card
  (score, accuracy, best combo, and your personal best for that song and level).
- `Esc` stops riding. Restarting the song (Previous, or seeking to the start) rides it again.

### How the road is made

- **Analysis** (about a second, in the background, while the music plays): note starts in three
  bands (bass, mids, highs), sustained sounds, loudness and the song's sections. A steady beat
  grid comes from a classic beat tracker, refined a few seconds later by the **Beat This!** AI
  model (ISMIR 2024), which is built into the exe and runs on the CPU at low priority.
- **The road** climbs slowly through calm parts and drops fast through loud ones, turning at
  section changes. Its speed follows the music: from 0.6× in calm parts to 1.5× in the loudest,
  where the view widens, the camera drops and streaks rush past.
- **Notes** sit on beats (and half- or quarter-beats on harder levels) where the song has a note
  start. Each band gets a home lane per section and walks around it, and every four bars the
  layout mirrors. Sustained sounds become holds; notes played over them become a hold's curves.
- Tracks and scores are kept in the library database, so a song you've ridden loads instantly.
  The next song in the queue is prepared while you ride.

### Settings

Settings → **Ride**: difficulty (Casual, Pro, Elite: more notes, more curves and a faster road;
scores are kept per level), what you ride in, 30 or 60 fps, an audio delay for wireless
headphones, and the AI beat model on or off. Settings → Storage → **Ride tracks** shows the saved
tracks and clears them (your scores stay).

![The Ride settings card](docs/ride-settings.png)

Ride in a hover ship, a car or a plane:

![The hover ship, the car and the plane on a loud stretch](docs/ride-craft.png)

## Install, update and uninstall (Windows)

Download from **[plexdio.kruxsys.com/download](https://plexdio.kruxsys.com/download)** (Windows 10/11 x64).
Both packages hold the same `plexdio.exe`; the files are not code-signed, so SmartScreen may warn on first
start (*More info → Run anyway*; the download page lists each file's SHA-256).

| | **Installer** `Plexdio-<ver>-win-x64-setup.exe` | **Portable zip** `Plexdio-<ver>-win-x64-portable.zip` |
|---|---|---|
| Installs to | `%LOCALAPPDATA%\Programs\Plexdio`, per user, no admin rights (all users offered when elevated) | Any folder: unzip and run `Plexdio\plexdio.exe` |
| Marker next to the exe | `installed` (written by the setup) | `portable` (in the zip) |
| Settings, queue | `%APPDATA%\Plexdio` | `Data\config` next to the exe |
| Library cache, play history, Ride, artwork/audio cache, downloads, logs, model | `%LOCALAPPDATA%\Plexdio` | `Data\cache` next to the exe |
| Plex sign-in | Windows Credential Manager ("Plexdio") | the same |
| Start menu, Add/Remove Programs (publisher KruxSYS) | yes, plus an optional desktop icon | no |
| Updates | downloads the new setup, checks SHA-256, runs it silently, restarts | downloads the new zip, checks SHA-256, swaps `plexdio.exe`, restarts |
| Uninstall | Settings → Apps; keeps settings and caches | delete the folder |

A bare `plexdio.exe` without a marker (older downloads, dev builds) is shown as *Standalone exe*: it
uses the same profile folders as an installed copy, so existing users keep their data, and its update
button opens the download page. `PLEXDIO_HOME` still overrides everything for test runs. The mode
is resolved in `paths.rs` (`paths::resolve`, unit-tested).

**Backup:** quit Plexdio (tray → Quit) and copy `%APPDATA%\Plexdio` (settings, queue and the
[playlists on this device](#playlists-on-this-device)) and, for play history, Ride
scores and downloads, `%LOCALAPPDATA%\Plexdio\db` and `…\offline`; a portable copy is backed up by
copying its folder. The sign-in is not part of a backup.

**Updates.** About 10 s after start and then at most once a day (the time is kept in the config),
Plexdio asks `https://plexdio.kruxsys.com/api/v1/version?channel=stable&current=<ver>&arch=<x64|x64-setup>`
with the user agent `Plexdio/<ver>`, Screvia's endpoint and format. It compares versions with
semver itself. A newer release shows a slim banner, a dot on Settings and a section in
**Settings → About** (mode, last check, *Check for updates*, *Automatically check for updates* (on by
default), channel, release notes link, *Update now*). Downloads are rejected unless size and SHA-256
match the manifest. A failed update offers the download page. Automatic checks fail silently (logged
only); nothing blocks start-up or playback. `--update-url URL` or `PLEXDIO_UPDATE_URL` points the app at
another server (staging, `mockplex --releases`). Privacy: [plexdio.kruxsys.com/privacy](https://plexdio.kruxsys.com/privacy).

## Linux

`Plexdio-<ver>-linux-x64.tar.gz` holds the binary, a `.desktop` entry, the icon, `install.sh` and
this README's Linux notes. Unpack it and run `./plexdio`, or `./install.sh` to install for your
user (`~/.local/bin`, app menu entry and icon); `./install.sh --uninstall` removes those and keeps
your data.

- **Requirements:** x86_64, glibc **2.30** or newer (Ubuntu 20.04, Debian 11, Fedora 32 and later),
  X11 or Wayland, and ALSA (`libasound.so.2`; PipeWire and PulseAudio systems get it from the ALSA
  plugin they install by default). Choosing another output device uses the ALSA device list.
- **Where things are kept:** `~/.config/Plexdio` (settings and the Plex sign-in token, mode 0600, not
  encrypted) and `~/.cache/Plexdio` (library cache, artwork, audio cache, downloads, logs). Settings →
  *Start with system* writes `~/.config/autostart/plexdio.desktop`.
- **Differences from Windows:** there is no tray icon, so closing the window quits; there are no
  self-updates (Settings → About links to the download page) and no portable mode. A second launch
  raises the running window rather than starting another copy. Discord and the mini-player work,
  the latter without always-on-top (most Wayland compositors ignore it).
- **Verified:** the tarball's binary on clean Ubuntu 20.04/22.04/24.04, Debian 12 and Fedora
  containers (screenshots and exit status), on X11 (sign-in, browsing, playback, output-device
  switching) and in a headless Wayland session (`labwc`/wlroots: title bar, minimise/restore, clean
  exit). Real sound was proven by pointing ALSA's default and a second device at files and watching
  the sample stream move at playback speed when the output was switched. Debian 11's container
  image could not be built (EOL repositories), so 2.30 (the newest symbol version the binary needs;
  it is linked against 2.31) is the floor here rather than a separately verified run.

## Android

`Plexdio-<ver>-android.apk` targets Android 8.0 (API 26) and later and contains `arm64-v8a` and
`x86_64` (emulator) libraries. Release APKs (0.2.0 on) are signed with Plexdio's release key, whose
certificate SHA-256 is
`29:FB:B4:F5:BB:4F:09:26:C9:C2:CE:13:67:EF:EF:23:7E:38:07:5D:51:67:B5:18:F4:E5:A6:E2:66:E0:CD:51`
(`apksigner verify --print-certs Plexdio-<ver>-android.apk`). An APK signed with a different key
cannot update one already installed. `versionCode` comes from the version (`1.2.3` → `10203`, so
0.2.0 is 200) and rises with every release. See [Releasing](#releasing) for where the key lives.

- **Install:** allow installation from unknown sources (or use `adb install`) and open the APK. It is
  not on Google Play or F-Droid yet.
- **Permissions:** internet and network state; notifications (Android 13+ asks once — the playback
  notification, lock-screen and media controls need it); a foreground service, declared as
  `mediaPlayback`, for background playback; a wake lock while playing. There is no storage
  permission: settings, cache and downloads live in the app's private storage, and the app never
  reads your music files (it streams and downloads through Plex).
- **Playback** continues in the background and with the screen off. The notification (and the media
  card on the lock screen and in the system media panel) shows the song and has previous, play/pause
  and next; headset buttons and other apps' media controls work through the media session. Losing
  audio focus, unplugging headphones or another app taking over pauses it. Signing out stops playback
  and removes the notification.
- **Back** closes the action sheet or dialog, then the Queue/Lyrics sheet, then the Now Playing
  sheet, then goes back a page; at the root it leaves the task, with playback continuing.
  **Swiping Plexdio away from Recents stops playback and quits;** use Home or Back to keep
  listening. The next launch restores the queue, paused.
- **Differences from Windows:** no tray, mini-player, Discord, autostart or self-updates (install a
  new APK). "Display" replaces the window-behaviour settings, and Settings → *Text size* (100–130 %)
  replaces the desktop zoom. Updates are the APK's business, so the update card is hidden.
- **Verified:** an x86_64 emulator (API 36) only: build, signature (`apksigner`), badging (`aapt2`),
  Gradle lint, install and launch, sign-in through the mock server with the browser hand-off, Home,
  album, artist, now playing, notification and media controls (including screen-off playback with
  the position advancing), the on-screen keyboard in Search, the Back sequence, rotation to
  landscape and back, and sign-out. The arm64 build is compiled and signed but has **not** been run
  on a real phone.

### Android performance / profiling

Plexdio draws with OpenGL ES on Android. If GL cannot start, it falls back to the CPU rasteriser,
and the app logs which one it uses. The CPU fallback has its own speed-ups: a direct window
buffer, crates built at opt-level 3 and fewer repaints. Swipe-away and system font or locale
changes no longer hang the app. To profile on a device or the emulator:

```sh
adb shell am start -n com.kruxsys.plexdio/.MainActivity --ez plexdio_profile true   # frame + lifecycle timings
adb shell am start -n com.kruxsys.plexdio/.MainActivity --ez plexdio_cpu true       # force the CPU renderer (A/B)
adb logcat -s Plexdio:I
ANDROID_SERIAL=<device> tools/android-perf.sh out/   # scripted scroll, idle, Home, switch, Back, swipe-away
```

The measurements, before and after numbers, and what was changed and why are in
[docs/android-perf.md](docs/android-perf.md). The numbers come from an emulator whose GPU and
compositor run on the host CPU. The GL path has not been measured on real hardware yet.

## Touch layout

The phone layout is not the desktop layout squeezed onto a small screen. Screenshots are rendered
from the desktop build with `--touch` at phone sizes (the Android emulator runs the same code):

| | |
|---|---|
| ![Touch Home: the bottom navigation under recently added and made-for-you card rows](docs/touch-portrait-home.png) | ![Touch album page with a stacked hero and 64 dp rows](docs/touch-portrait-album.png) |
| **Now Playing sheet** | **Landscape** |
| ![Now Playing sheet with large art and a full set of transport controls](docs/touch-portrait-now-playing.png) | ![Landscape layout with a navigation rail and a two-column now playing sheet](docs/touch-landscape-now-playing.png) |
| **Multi-select** | **Playlist editing** |
| ![Multi-select with a selection bar](docs/touch-portrait-multi-select.png) | ![Playlist edit mode with drag handles](docs/touch-portrait-playlist-edit.png) |
| **A playlist on this device, in Edit mode** | |
| ![A playlist on this device with Plex and YouTube songs, remove buttons and drag handles](docs/touch-portrait-local-playlist.png) | |

- A 64 dp bottom bar switches Home, Search, Library, Playlists and Settings; in landscape and on
  tablets (600 dp or wider) it becomes a 72 dp rail on the left.
- The mini bar above the navigation opens the Now Playing sheet (swipe down or Back closes it);
  Queue and Lyrics open as full-screen sheets. Song actions are the same list as the desktop
  right-click menu, shown as a bottom action sheet with 48 dp rows.
- Track rows are 64 dp: art, title and artist, plus album (600 dp or wider) and duration
  (480 dp or wider) and a ⋮ button. Tapping a row plays it; long-pressing selects and enters
  multi-select with the usual bar. Grids show 2 columns at phone widths, 3 on a 600 dp tablet.
- Every target is at least 48 dp: `tests/touch_layout.rs` renders the real app headlessly at
  412×915 and 915×412 against the mock server and fails on any smaller interactive rect or a row
  under 56 dp. Android always uses this layout; `--touch` or `PLEXDIO_TOUCH=1` on the desktop does
  the same for development and these screenshots.

## Playlists on this device

**New playlist** asks where it goes: **On this device** or **Plex server**. A playlist on this device
is a file of Plexdio's own. It can hold Plex tracks and YouTube Music songs in any order, and creating,
editing or playing it changes nothing on Plex or YouTube.

| New playlist | A mixed playlist |
|---|---|
| ![New playlist dialog with the choice between On this device and Plex server](docs/local-playlist-new.png) | ![A playlist on this device: Plex songs and YouTube songs in turn, a YouTube song playing](docs/local-playlist-mixed.png) |
| **Playlists page** | **Add to playlist** |
| ![Playlists page: playlists on this device carry a badge](docs/local-playlists.png) | ![Add to playlist menu with the groups On this device and Plex server](docs/local-playlist-add.png) |

- *On this device* is preselected when the songs include a YouTube song or the server can't be
  reached; otherwise *Plex server* is.
- Add songs, selections, albums, mixes or **whole playlists** (the **+** on their page), from Plex or
  YouTube Music. A long YouTube playlist is loaded to its end first; if that fails, the message says
  how many songs were added.
- Rename, delete, remove and drag work as usual, offline too. Play, shuffle and the queue go straight
  from one source to the other.
- **Songs that can't be shown** (YouTube Music is off, they are on another server or in another
  library, or they left your library) are hidden and skipped, but stay in the playlist at their place.
  The page says how many and why.
- **Download** keeps the playlist's Plex songs and follows your edits; YouTube songs are not downloaded.
- They survive re-syncs, *Clear cache*, switching servers and signing out, but they are **only on this
  device**: not synced and not on your server. They are in `local_playlists.json` in the config folder;
  on Android, uninstalling the app deletes it. Where that is on each system and how to back it up:
  [docs/youtube-music.md](docs/youtube-music.md#playlists-on-this-device).

## YouTube Music (optional)

Settings → **YouTube Music** adds a YouTube Music tab: YouTube Music's Home and search, in
Plexdio's own widgets. Its albums, artists and playlists open in the usual pages. **Off by
default**, and with it off Plexdio makes no request to YouTube at all.

- **No account**: YouTube Music is used without signing in, so your YouTube library (liked songs,
  saved albums, your playlists) isn't shown. A sign-in saved by an earlier version is deleted.
- **Playback**: songs are resolved when they start, through a small table of YouTube clients that
  hand out plain AAC streams (no JavaScript engine, no new dependencies). They use the normal audio
  and artwork caches and their settings.
- **Quality**: **High (Auto)**, about 128 kb/s AAC (the default), or **Low**, about 48 kb/s
  HE-AAC. There is no Normal tier: these clients offer no AAC stream in between. It applies from
  the next song.
- **yt-dlp fallback (Windows, Linux)**: if no client can stream a song, Plexdio asks yt-dlp, with
  the same quality. **Install yt-dlp** in Settings downloads the official binary from the latest
  yt-dlp GitHub release, checks it against the release's `SHA2-256SUMS` and keeps it in `bin` in
  Plexdio's settings folder (`%APPDATA%\Plexdio\bin`, `Data\config\bin` beside the portable exe,
  `~/.config/Plexdio/bin`); then the button reads **Update yt-dlp**. A yt-dlp on your PATH is
  used when Plexdio hasn't installed one.
- **On Home**: a YouTube Music row (quick picks and the first shelves of YouTube Music's Home)
  between Made for you and Your playlists, loaded in the background.
- **Playlists**: a YouTube song added to a Plex playlist goes in as the matching Plex track when
  there surely is one; otherwise it is kept on this device (`playlist_overlay.json`) and shown in
  the playlist with a **YouTube** label. A [playlist on this device](#playlists-on-this-device) keeps
  YouTube songs as they are.
- **Limits**: no offline downloads, ratings, radio, lyrics, or reporting to Plex for YouTube songs.

Tested anonymously against the real service (pages, search, and a song resolved, downloaded and decoded);
everything else was tested against `mockplex`'s YouTube Music mock. The full guide, cache paths,
the overlay file and what to update when YouTube changes its streams:
[docs/youtube-music.md](docs/youtube-music.md).

| YouTube Music tab | A Plex playlist with a YouTube song |
|---|---|
| ![YouTube Music tab](docs/youtube-music.png) | ![Merged playlist](docs/youtube-music-playlist.png) |

## Status

**In development.** Tested against **mockplex**, the mock Plex server in this repository, on
Windows (Wine and a real Windows 11 VM), Linux (X11 and Wayland) and an Android emulator. **It has
never talked to a real Plex server or plex.tv.** Cast is experimental. On Windows real audio output
has not been checked (there is no audio device in Wine or the VM); on Linux it was checked through
ALSA file captures, and on Android the emulator's audio device was not listened to.

| Area | Verified |
|---|---|
| Cross-build, PE32+ x86-64, system-DLL-only imports | ✅ every build (`./build.sh`) |
| PIN sign-in, token storage, server/library selection | ✅ mock server, Wine + Windows 11 |
| Full/delta sync, offline start from cache, 100 000 tracks | ✅ mock server, Wine + Windows 11 |
| Browsing, artwork, virtualised scrolling, search | ✅ Wine + Windows 11 screenshots |
| Gapless, crossfade, gain, seek, prefetch | ✅ sample-accurate unit/integration tests |
| Equaliser (response, bypass, presets, editor) | ✅ unit tests + Wine (editor, saved settings) |
| Download reconnect after a dropped connection | ⚠️ code review only (no fault-injection test yet) |
| Queue, shuffle/repeat, resume, timeline/scrobble/rating | ✅ tests + mock request log |
| Radio page, autoplay, Home mixes, Fans also like | ✅ mock server (sonic on and off) + Wine |
| Playlist editing (create/add/move/remove/rename/delete) | ✅ integration tests + Linux build against the mock |
| Playlists on this device (mixed sources, offline edits, hidden songs, damaged/newer file, downloads) | ✅ unit and integration tests with the mock's request log + Linux build, desktop and touch; created, played and kept over a restart on the Windows 11 VM; created, edited and kept over a restart on an Android emulator (Plex songs only) |
| Multi-select, library sorts/filters/jump bar, search keys | ✅ unit tests + Linux build against the mock |
| Lyrics (LRC/TXT/JSON parsing, synced panel, cache) | ✅ unit tests + mock lyric streams |
| Downloads (pins, resume, offline play, pending scrobbles) | ✅ integration tests + Linux build offline; download on Windows 11 VM |
| Cast / multi-cast (discovery, play queue, commands, timeline) | ✅ against the mock's fake players only |
| Visualiser, zoom, track info | ✅ unit tests + Linux build screenshots |
| Ride (analysis, AI beats, maps, steering, scores, carry-on, settings) | ✅ unit tests on synthetic drums, preview tool on real songs, Linux build + Windows 11 VM against the mock (60 fps; Beat This! ~2 % of song length) |
| Now playing visualiser (9 looks, full screen, pause fade) | ✅ unit tests, preview tool, Linux build, Windows 11 VM full screen (~26 fps, ~24 % of a core) |
| Discord Rich Presence protocol | ✅ test against a fake Discord socket; Wine (no Discord → retries quietly) |
| YouTube Music (tab without an account, mixed queue, playlist overlay, cache) | ✅ against mockplex's InnerTube mock (Linux build, headless tests); anonymous search + stream against real YouTube |
| Themed title bar, mini-player, settings layout, KruxSYS look | ✅ Wine screenshots; Windows 11 VM (every page, tray and taskbar icons on light and dark taskbars, exe version info) |
| Off-screen window rescue (display change, sleep) | ✅ unit tests + Windows 11 VM (window pushed to 5000,5000 came back in 3 s) |
| Settings persistence, tray, media keys, shortcuts | ✅ Wine |
| SMTC overlay (metadata, status, timeline, buttons) | ✅ Windows 11 VM |
| Installer (Inno Setup 7): wizard, per-user install, Start menu, Add/Remove Programs (KruxSYS, version), uninstall keeping data | ✅ Windows 11 VM (0.1.0, 2026-11-25); silent install/uninstall under Wine |
| Installed update: check finds 0.1.1, download + SHA-256, silent setup, relaunch as 0.1.1, settings kept | ✅ Windows 11 VM against `mockplex --releases` with a throwaway 0.1.1 |
| Tampered SHA-256 in the manifest aborts, nothing installed or left behind | ✅ Windows 11 VM + integration tests |
| Portable zip: `Data\` next to the exe, About shows Portable, in-app update swaps the exe and keeps `Data\` | ✅ Windows 11 VM (0.1.0 → 0.1.1) + integration tests |
| Offline start (outbound blocked): normal start, failed check only logged | ✅ Windows 11 VM (firewall rule) |
| About settling to "Updated to x.y.z", setup cleanup after update, uninstall "data kept" note | ✅ unit tests + Windows 11 VM re-run (final 0.1.0 → throwaway 0.1.1 built from the same commit): About shows "Updated to 0.1.1" with no update offered, only `setup-0.1.1.log` left in `%TEMP%\Plexdio-update`, uninstall message names the kept folders and both survive |
| Installing over a running Plexdio (in the tray, close-to-tray on; `setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP-`) | ✅ Windows 11 VM: the Restart Manager finds it and asks it to close; Plexdio treats that as a window close and stays in the tray, so after Restart Manager's 30 s timeout setup ends it (`Shutting down applications using our files. (forced)`), installs, and `[Run]` starts it again (new process). Settings intact. App updates don't hit the wait: the app quits itself before the setup runs |
| All-users install (`/ALLUSERS`, elevated) | ✅ Windows 11 VM: `C:\Program Files\Plexdio`, HKLM Add/Remove Programs entry (Plexdio 0.1.0, KruxSYS), common Start menu link; silent uninstall removes all three and keeps user data |
| Website: pages, empty state, manifests, downloads with matching SHA-256, headers | ✅ staging stack (curl + Playwright, desktop and mobile) |
| Linux build: tarball, glibc 2.30, X11 + Wayland, ALSA output and device switching | ✅ clean Ubuntu 20.04/22.04/24.04, Debian 12, Fedora containers; headless labwc session; ALSA captures piped to files |
| Linux single instance (second launch raises the window) and XDG autostart | ✅ unit tests + Xvfb :77 |
| Touch layout: bottom nav and rail, sheets, action sheets, long-press select, Edit mode, 48 dp targets | ✅ `tests/touch_layout.rs` at 412×915 and 915×412 + desktop `--touch` screenshots |
| Android APK: build, sign, install, launch, sign-in, browse, play | ✅ x86_64 emulator (API 36); arm64 compiled and signed, not run on a phone |
| Android media session, notification, headset/media controls, focus loss, screen-off playback, sign-out teardown | ✅ emulator (`dumpsys media_session`, notification shade, screen off) |
| Android on-screen keyboard, Back sequence, rotation, text size | ✅ emulator + logcat free of panics/ANRs |
| Real audio output | ❌ no audio device in Wine or the VM (null sink path); Linux checked through ALSA file captures; Android emulator audio not listened to |
| Real Discord client, Windows live-resize, title bar drag/snap on Windows | ❌ not checked on a real Windows desktop yet |
| Real Plex account, real server, Plex Pass sonic data | ❌ not available in this environment |
| plexdio.kruxsys.com itself (DNS, TLS, proxy), updates from the live site | ⚠️ 0.6.0 is published for all platforms (Windows setup and portable, Linux, Android) on the live stack (2026-12-16, stable): `/api/v1/version` reports 0.6.0 for all four packages, with SHA-256s matching `SHA256SUMS`, checked on the stack's LAN port; DNS/TLS/proxy not checked from here |

**Not verified on this build:**

- plexdio.kruxsys.com itself (DNS, TLS, the reverse proxy) and updates fetched from the live site.
- Updating an installed 0.1.0 to 0.2.0 on Windows from the real site (the update path itself was
  tested on the VM with `mockplex --releases`).
- A real Plex account, server or plex.tv, and real audio output.
- The SmartScreen prompt: the VM copies were not downloaded from the internet, so Windows never flagged them.
- The beta channel fetched from the app: only the server side (`?channel=beta` manifests) was checked.
- A graceful close of a running Plexdio by the installer (it is ended after the Restart Manager timeout,
  see above); a once-a-day recheck over real time (unit-tested only).
- Android on a real phone (only the x86_64 emulator ran; the arm64 library is built and signed), a
  real Android audio output path (Oboe/AAudio on a phone), and Google Play/F-Droid distribution.
- A real desktop Wayland session with a compositor other than labwc (only labwc/wlroots was used in
  a headless container; weston and cage were not tried), and the Linux build on a distro older than
  Ubuntu 20.04 (the binary's newest symbol is `GLIBC_2.30`, but nothing older than 20.04 was run).
- MPRIS on Linux (not implemented) and global media keys under Wayland (compositors do not offer
  them without a portal; keyboard shortcuts inside the window work).

The update acceptance run on the VM used a local `mockplex --releases` server instead of the
staging site (the VM cannot reach the Docker host), a throwaway 0.1.1 built from a temporary
worktree (never committed or published), and `PLEXDIO_UPDATE_URL`. Screenshots are kept with the
project's pipeline notes.

## Build

Requirements: Rust stable. Windows needs the `x86_64-pc-windows-gnu` target and a MinGW-w64
linker; Linux needs `zig` + `cargo-zigbuild` and the ALSA headers (`libasound2-dev`); Android needs
the SDK/NDK and cargo-ndk from `tools/setup-android.sh`. SQLite is compiled in; there is nothing
else to install.

```sh
./build.sh          # release build -> dist/plexdio.exe (+ dist/plexdio.ico)
./build.sh linux    # -> dist/Plexdio-<ver>-linux-x64.tar.gz (+ .sha256)
./build.sh android  # -> dist/Plexdio-<ver>-android.apk (+ .sha256)
./build.sh all      # dist + linux + android
./build.sh release  # installer + portable zip + manifests (see Releasing)
./build.sh test     # or: cargo test --workspace
make dist           # same as ./build.sh
```

`./build.sh linux` uses `cargo zigbuild --target x86_64-unknown-linux-gnu.2.31` and prints the
newest glibc symbol version the binary needs (the README quotes it); the tarball is built from
`packaging/linux/` (`plexdio.desktop`, `install.sh`, `README.txt`).

`./build.sh android` runs `cargo ndk` for `arm64-v8a` and `x86_64`, bundles `libc++_shared.so`,
and lets Gradle (`android/`, AGP 8.13, Java only — no Kotlin or AndroidX) assemble the signed
release APK. The signing settings come from `PLEXDIO_SIGNING_ENV` (default
`../secrets/android-signing.env`, see [Releasing](#releasing)) or, without that file, from the
environment; with neither, the build uses a local debug key and names the APK `…-android-debug.apk`:

```sh
export PLEXDIO_KEYSTORE=/path/to/plexdio-release.jks
export PLEXDIO_KEYSTORE_PASS=...        # also the key password unless PLEXDIO_KEY_PASS is set
export PLEXDIO_KEY_ALIAS=plexdio
export PLEXDIO_KEY_PASS=...             # optional
```

See [`.env.example`](.env.example) for the same variables (`.env` itself is git-ignored). The release
keystore must be backed up: Android only accepts an update signed with the same key. `tools/setup-android.sh`
installs the pinned SDK platform 36, build-tools 36.1.0, NDK 28.2.13676358, the two Rust targets and
cargo-ndk 3.5.4, then prints the environment to export (`eval "$(tools/setup-android.sh --env)"`).

`build.sh` prints the size and the DLL import table; it must list only system DLLs
(`KERNEL32`, `USER32`, `GDI32`, `ole32`, `combase`, `ws2_32`, `bcryptprimitives`, …) and no
`libgcc_s_seh-1.dll` / `libwinpthread-1.dll` / `msvcp*.dll`.

The app also builds and runs natively on Linux (`cargo run -p plexdio`, the same code as the
tarball) and on Android through `crates/plexdio-android` (the cdylib JNI entry point). Platform
features are gated on `platform::caps()`; every Windows-specific module has a stub elsewhere and
`platform/linux.rs` / `platform/android/` hold the Linux and Android integrations.

Release profile: `opt-level="z"`, fat LTO, one codegen unit, stripped, static C runtime.

## Releasing

The version lives in one place: `[workspace.package] version` in `Cargo.toml`. The app (About, the
update check), the exe's version resource (winresource), the installer (`/DAppVersion`), the file
names and the manifests all take it from there.

1. Bump `version` in `Cargo.toml` and add a `## [x.y.z] - YYYY-MM-DD` section to
   [CHANGELOG.md](CHANGELOG.md) (Keep a Changelog). Commit.
2. `./build.sh release` (add `--channel beta` for a preview). It:
   - cross-builds the exe and checks its imports against `tools/allowed-imports.txt`;
   - packs `Plexdio-<ver>-win-x64-portable.zip` (`Plexdio\plexdio.exe`, the `portable` marker,
     `README.txt`, `LICENSE.txt`; fixed timestamps);
   - builds `Plexdio-<ver>-win-x64-setup.exe` from `installer/plexdio.iss` with Inno Setup 7 under Wine;
   - writes SHA-256 sums, `NOTES.md` (the CHANGELOG section) and the manifests into `releases/`
     (git-ignored, a mirror of the site's volume) through `tools/release_manifest.py`;
   - copies the packages and `SHA256SUMS` to `dist/`;
   - publishes into the live site's volume `live-plexmusicplayer_plexdio-releases`
     (`--volume NAME` for another one, `--no-publish` to stop before).

   It refuses a version that is already in `releases/`, a version without a CHANGELOG section, and
   publishing a version the volume already has. A published version is never replaced: bump instead.

   It also builds `Plexdio-<ver>-linux-x64.tar.gz` (as `./build.sh linux`) and the release-signed
   `Plexdio-<ver>-android.apk` (as `./build.sh android`), and stages all four packages with their
   SHA-256 sums; `--no-android` leaves the APK out. The packages are `arch` values in the manifests:
   `x64-setup`, `x64`, `linux-x64` and `android`. Only the Windows ones update themselves; the other
   two manifests exist so the download page asks `/api/v1/version` the same way for every package.
   `--no-linux --no-android` makes a Windows-only release: the Linux and Android manifests keep
   offering the last version that had those packages.

   **Android release key.** It is not in the repository: `PLEXDIO_SIGNING_ENV` (default
   `../secrets/android-signing.env`, i.e. `/work/projects/plexmusicplayer/secrets/`, mode 600) sets
   `PLEXDIO_KEYSTORE` (`secrets/plexdio-release.jks`, RSA 4096, alias `plexdio`, valid to 2054),
   `PLEXDIO_KEYSTORE_PASS`, `PLEXDIO_KEY_ALIAS` and `PLEXDIO_KEY_PASS`, exported for the Gradle step
   only. `release` refuses to build without it and fails if the APK is signed by `CN=Android Debug`
   or lacks a v2 or v3 signature. A plain `./build.sh android` without the file signs with the debug key
   and names the APK `…-android-debug.apk` (never published). The key was generated by the pipeline
   on 2026-12-02. **Back up `secrets/plexdio-release.jks` and `secrets/android-signing.env` to offline
   storage: they are in neither git nor the volume backup, and without them Android users can never
   update in place again.**
3. Website changes (pages, nginx) go live with `propose_service_update`; the operator applies it.
   Release files don't need a deploy: `./build.sh publish [--volume NAME]` copies a staged version into
   the volume, and the site serves it at once (manifests are `no-cache`). Staging uses
   `stage-plexmusicplayer_plexdio-releases`, a local `docker compose up` uses
   `dev-plexmusicplayer_plexdio-releases`.

Inno Setup: `ISCC` defaults to `~/.wine/drive_c/is7/ISCC.exe` (Inno Setup 7 installed under Wine with
`innosetup-7.x.exe /VERYSILENT /DIR=C:\is7`); set `ISCC=` for another path. `tools/make_installer_art.sh`
redraws the wizard images from `installer/wizard.svg` and the logo.

## Website (plexdio.kruxsys.com)

`compose.yaml` + `service.json` run the website as an ai-pipe service: one `web` service
(`nginxinc/nginx-unprivileged:1.30.6-alpine`, pinned by digest, non-root, read-only root, no published
ports), built from `site/`. Like Krunk's site and unlike Screvia's, there is no API, database or
secret: Screvia's routes and formats are served from static files.

| Route | Answer |
|---|---|
| `/`, `/download`, `/changelog`, `/docs`, `/privacy` | the site (`site/pages/*` in `_layout.html`, rendered at image build; `site/static/` assets; screenshots are WebP copies of `docs/*.png`, `site/tools/make-images.sh`) |
| `/healthz` | `200 ok` from the image alone (the health path in `service.json`) |
| `/api/v1/version?channel=stable\|beta&arch=x64\|x64-setup\|linux-x64\|android` | `updates/<channel>/<arch>.json` from the volume, 404 JSON when nothing is published; other values never reach a path |
| `/api/v1/releases` | `api/releases.json` (every package with `notes_html`), `[]` when empty |
| `/downloads/<ver>/<file>` | release files with exact types, `Content-Length`, `attachment`, immutable caching |

The download and changelog pages read the two API routes in the browser and show *No release
published yet* while the volume is empty.

**Configuration** (`.env`, see [.env.example](.env.example); all optional, no secrets):
`MANIFEST_CACHE_CONTROL` (default `no-cache`) and `DOWNLOAD_MAX_AGE` (default one year).

**Data:** only the named volume `plexdio-releases` (`live-plexmusicplayer_plexdio-releases` on the
live stack): `downloads/<ver>/` (setup, zip, tarball and APK from 0.2.0, `SHA256SUMS`, `NOTES.md`), `api/releases.json` and
`updates/<channel>/<arch>.json`. Redeploys keep it; only `docker compose down -v` deletes it. It can
always be rebuilt from `releases/` with `./build.sh publish`, but back it up anyway:

```sh
docker run --rm -v live-plexmusicplayer_plexdio-releases:/r:ro -v "$PWD":/b alpine:3.22 tar czf /b/plexdio-releases.tgz -C /r .
docker run --rm -v live-plexmusicplayer_plexdio-releases:/r -v "$PWD":/b alpine:3.22 sh -c 'tar xzf /b/plexdio-releases.tgz -C /r && chmod -R a+rX /r'   # restore
```

## Running against the mock server

```sh
cargo run -p mockplex -- --port 32500           # fixture library: 5 artists, 7 albums, 25 tracks
cargo run -p mockplex -- --port 32500 --synthetic 100000   # large-library stress test
./dist/plexdio.exe --plex-tv-url http://127.0.0.1:32500
```

The endpoint can also be set with `PLEXDIO_PLEX_TV_URL`. The mock auto-approves the PIN after
a couple of polls and serves a JSON Plex API on both the plex.tv and the PMS paths, including
`/related` hubs (similar artists) and `/nearest` (sonic radio). Other switches:
`--manual-approve`, `--no-sonic` (exercise the radio fallback), `--quiet`, and broken audio for
playback-failure tests: `--bad-part ID[:html|empty|garbage]`, `--bad-transcode ID[:…]`,
`--sticky-transcode-sessions`, `--strict-sessions` (see
[docs/troubleshooting.md](docs/troubleshooting.md)).

`mockplex.exe` is also cross-compiled (`cargo build --release -p mockplex --target
x86_64-pc-windows-gnu`) so the player can be tested on a Windows machine without a network. On
Android, start the app with the server address as an Intent extra (the desktop's `--plex-tv-url`):
`adb shell am start -n com.kruxsys.plexdio/.MainActivity --es plex_tv_url http://10.0.2.2:32500`
(with `mockplex --bind 0.0.0.0`; an emulator reaches its host as 10.0.2.2).

`mockplex --releases DIR [--port N] [--bind ADDR]` serves a releases folder (as written by
`./build.sh release --releases-dir DIR`) with the website's update routes, for testing updates where
the site is out of reach: `plexdio.exe --update-url http://127.0.0.1:N`.

Environment variables: `PLEXDIO_HOME` (put config and caches in one folder, for side-by-side
test runs), `PLEXDIO_LOG` (`error`…`trace`), `PLEXDIO_PLEX_TV_URL`, `PLEXDIO_UPDATE_URL`,
`PLEXDIO_DISCORD_CLIENT_ID`. Command line: `--plex-tv-url URL`, `--update-url URL`, `--no-browser`;
`--uninstall` (run by the uninstaller) removes the start-with-Windows entry and exits.

## Architecture

```
crates/plexdio
  main.rs            single instance, logging, config, launch, Plexify migration
  build.rs           exe icon and version info (KruxSYS), build hash/date for About
  config.rs          %APPDATA%\Plexdio\config.json
  secure_store.rs    Credential Manager -> DPAPI file fallback
  logging.rs         rotating file log (1 MB x 3)
  discord.rs         Discord Rich Presence over the local IPC pipe
  cover_art.rs       public album-cover lookup (Deezer, iTunes) for Rich Presence
  plex/              HTTP client, PIN auth, resource/connection racing, models, endpoints,
                     remote control of other players (cast)
  cache/             SQLite schema/db (+ migrations), full+delta sync, artwork disk cache,
                     offline downloads (pins, download worker)
  library_model.rs   compact in-memory indexes (interned Arc<str>) for lists and search
  local_playlists.rs playlists on this device: the file, its edits, what a library shows of it
  audio/             source (progressive download, range resume/seek), symphonia decoder,
                     mixer (gapless/crossfade), gain, 10-band equaliser, sinks (cpal / null),
                     sample tap for the visualiser
  player/            mixes, radio, similar artists, reporting, session resume, lyrics
                     parser, cast sessions
  ui/                CPU-rendered egui: runner, app state, views, title bar, theme (KruxSYS
                     tokens), brand marks (vector Plexdio/KruxSYS logos), EQ editor,
                     icons, artwork cache, visualiser (FFT), retrovis/ (Now playing
                     visualiser: canvas, feedback warps, palettes, analysis, 3D, presets),
                     app/ride.rs (Ride mode on the Now playing page)
  game/              Ride: song analysis (onsets, beat grid, sections), Beat This! AI tier,
                     background build, map generator, song clock, ride rules, 3D renderer
  update/            update check (manifest, semver, schedule), verified downloads, silent
                     installer run, portable exe swap
  win/               tray + media keys, SMTC, autostart, single instance, Wine workarounds
  platform/          per-OS capabilities; linux.rs (single instance, XDG autostart, open_url),
                     android/ (JNI bridge, media session commands, insets, Back, logcat)
  ui/layout.rs       touch mode, breakpoints, grid columns, long-press, Back order, 48 dp audit
  ui/app/touch.rs    bottom nav/rail, mini bar, Now playing/Queue/Lyrics sheets, action sheets
crates/plexdio-android  cdylib: android_main + the Java_com_kruxsys_plexdio_NativeBridge_* JNI exports
crates/mockplex      mock plex.tv + Plex Media Server (tiny_http), including playlist writes,
                     lyric streams and fake remote-controllable players; --releases mode
android/             Gradle project (AGP 8.13, Java only): MainActivity (NativeActivity, insets,
                     IME, Back), PlaybackService (MediaSession, notification), NativeBridge
packaging/linux/     .desktop entry, install.sh, the tarball's README
installer/           Inno Setup script, wizard art, the "installed" marker
site/                the plexdio.kruxsys.com website (pages, assets, nginx, Dockerfile)
tools/setup-android.sh      pinned SDK, NDK, Rust targets and cargo-ndk for ./build.sh android
tools/release_manifest.py   changelog notes, portable zip, SHA-256 and update manifests for releases
assets/brand         Plexdio and KruxSYS logos (SVG); the icons are rendered from them
assets/models        Ride's beat model (ONNX, embedded; see its README)
tools/make_icons.py  regenerates assets/icon.ico, icon.png, icon64.rgba, discord-icon.png
```

Notable choices:

- **CPU-rendered egui** (winit + softbuffer + a software egui renderer) instead of an OpenGL
  backend: the test VM only exposes OpenGL 1.1, and software painting is plenty for a UI at
  four frames a second. It also keeps the import table system-only. The renderer
  (`vendor/hdrshot-egui-backend`, patched) draws each frame in horizontal bands on all cores:
  scrolling the album grid in a maximised 2560×1440 window went from about 125 ms a frame on
  one core to 31 ms with 4 threads and 11 ms with 32 (`PLEXDIO_PROFILE=1` logs the timings;
  `PLEXDIO_RENDER_BANDS=1` brings back the old single-threaded path).
- **On-demand painting.** The UI only redraws for input, for the four-per-second seek-bar
  tick while playing, when a worker reports progress, and on every size change (Windows'
  modal resize loop would otherwise hold the old frame until the mouse is released).
- **Own title bar.** The native frame is off (`with_decorations(false)`); `ui/titlebar.rs`
  draws the bar and handles move, maximise and edge resizing through winit.
- **Plain threads, no async runtime.** HTTP, sync, decoding, artwork, radio/similar lookups
  and Discord run on worker threads and talk to the UI over channels; this keeps RAM and
  binary size down.
- **No XML.** Every request asks for `application/json`.

Data locations (installed and standalone; a portable copy uses `Data\config` and `Data\cache` next to
the exe instead): `%APPDATA%\Plexdio\config.json` (settings, resume queue),
`%LOCALAPPDATA%\Plexdio\db\*.sqlite` (library cache, plus Ride tracks and scores), `…\images`
(artwork, LRU), `…\audio` (audio cache, LRU), `…\models` (Ride's beat model, unpacked from the
exe), `…\logs\plexdio.log`.

## Footprint

Release exe: **26 254 336 bytes (25.0 MiB)**, PE32+ x86-64, system DLLs only. About 11 MB of
that is Ride's beat model and 3 MB its runtime (rten); the player itself is about 10 MB. The model
is unpacked once into `…\models` on first use.

The same code as a Linux ELF is **29 156 384 bytes (27.8 MiB)** in a 15.1 MiB (15 829 377-byte) tarball. The Android
APK is **68 525 952 bytes (65.4 MiB)**, most of it the same model for both ABIs (arm64 and x86_64)
plus the C++ runtime. On every platform the model is unpacked once into the cache folder (or the
app's private storage) on first use.

| Environment | Library | Idle working set | Idle CPU | Playing CPU |
|---|---|---|---|---|
| Windows 11 VM¹ | 25 tracks | 69.8 MB (private 44.6 MB) | 0.05 % of a core | 4.5 % of a core |
| Windows 11 VM¹ | 100 000 tracks | 113.6 MB (private 84.8 MB) | 0.05 % of a core | — |
| Wine on Linux | 25 tracks | 84 MB (includes Wine) | 0.10 % of a core | 2.6 % of a core (mini-player, EQ on) |

¹ Measured on the Plexify build before the equaliser, Discord and the new UI; not re-measured
yet. The small visualiser redraws at 30 frames a second while on and playing (it is off by
default); its CPU cost has not been measured on the VM yet.

The **Now playing visualiser** costs about 0.5–2.5 ms per frame for the effect at 320 px wide
(3–4 ms on the VM). Its picture is scaled straight into the window buffer (`VideoFrame` in
`ui/runner.rs`) under egui's shapes, not drawn as an egui image, so the software renderer only
redraws the overlay. On the Windows 11 VM in full screen (1280×800) that is about 26 fps at
**~24 % of one core** (it was ~70 % through egui). It only runs while the page is open and music
plays; after a pause fades out it uses nothing. The log reports its frame rate every 10 s while
the page is open, and `PLEXDIO_PROFILE=1` logs where each frame's time goes (ui, tessellate,
fill, egui render, video, present).

**Ride** draws its game picture at 480 px wide in about 0.4 ms per frame (2.7 ms on the VM), over
the visualiser, which stays at its own frame rate. On the Windows 11 VM in full screen it holds
60 fps at roughly 50 % of one core. That figure is inflated by the mock server's 8-second songs,
which keep fading the song overlay in; 30 fps (Settings → Ride) roughly halves it. Analysing a
song takes about a second (decode and analysis). The Beat This! pass takes about 2 % of the song's
length (about 5 s for a 4-minute song on the VM), at below-normal priority, while the music plays.

The 100 000-track case is the stress case: the compact in-memory index plus the 24 MB SQLite
cache push the *working set* past 100 MB, while private memory stays under it. A library of a
few thousand tracks sits around 70 MB. Sync of 112 000 rows takes 3.1 s on the VM (~200 ms to
rebuild the in-memory model); first paint of the full list is immediate because lists are
virtualised.

## Wine notes

The app runs under Wine with two adaptations, both in `src/win/`:

- winit's hidden "Thread Event Target" window is hidden at start-up. Wine never delivers the
  `WM_PAINT` winit schedules on it, so the event loop would spin a core (see
  `win::fix_wine_event_target`).
- The System Media Transport Controls are not connected on Wine: the stub accepts the
  connection but never raises button events, and keeps the UI thread busy. Media keys still
  work through `RegisterHotKey`.

With Wine's default settings the X11 window manager still draws its own frame over the top
of the window, covering Plexdio's title bar. To see the app as it looks on Windows, turn that
off (the screenshots above come from the Linux build against the mock server, which draws the
same frame):

```sh
wine reg add "HKCU\Software\Wine\X11 Driver" /v Decorated /t REG_SZ /d N /f
```

Wine has no tray area, no audio device and no Discord, so the tray icon/menu, real sound and
Rich Presence cannot be checked there. `tools/wine-app.sh stats` measures the app's CPU and
memory under Wine.

## Troubleshooting

A song that will not play is skipped, and the banner names it. If a song shows "unsupported
or corrupt audio", [docs/troubleshooting.md](docs/troubleshooting.md) covers what the log
line means and how to clear the audio cache by hand.

## Testing

```sh
cargo test --workspace                                  # 439 tests: parsing, sync, audio, EQ, queue, playlists, downloads, cast, Ride, ...
cargo test --workspace --target x86_64-pc-windows-gnu   # same suite under Wine
cargo test -p plexdio --test touch_layout               # touch mode at 412×915 and 915×412, 48 dp audit
semgrep scan --config p/default --metrics off crates     # 0 findings
cargo run --release -p plexdio --example retrovis_preview # renders every Now playing look to target/retrovis/*.png
cargo run --release -p plexdio --example ride_preview -- --ai --frames --gallery --clicks SONG...  # Ride timelines, ride shots, README shots, beat-click WAVs
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --target x86_64-pc-windows-gnu -- -D warnings
cargo ndk --platform 26 -t aarch64-linux-android clippy -p plexdio --lib -- -D warnings   # Android
```

The integration tests start an in-process mock server and cover the PIN flow, connection
racing with a dead connection, paging, full and delta sync with add/update/delete, offline
reads, the queue and shuffle rules, radio with and without sonic data, similar artists from
the related hubs, and the audio pipeline (gapless sample counts, crossfade length,
ReplayGain application) with generated fixtures, playlist editing, downloads (full, resumed
and failing) and casting to the mock's fake players. Unit tests cover the equaliser (bit-exact
bypass, band gain, drawn response), the Discord IPC exchange against a fake Discord socket,
the LRC parser, the visualiser's FFT, the cache schema migration, selection and the library
filters.

## Other KruxSYS projects

- **[Krunk](https://kruxsys.com/projects/krunk/)**: a lightweight, privacy-minded web browser for
  Windows and Android ([krunk.kruxsys.com](https://krunk.kruxsys.com/)).
- **[Screvia](https://kruxsys.com/projects/screvia/)**: screenshots, screen recording and sharing
  for Windows.

More at [kruxsys.com](https://kruxsys.com/).

---

<p align="center">
  <a href="https://kruxsys.com/"><img src="assets/brand/kruxsys.svg" width="24" height="24" alt="KruxSYS"></a><br>
  <sub>© 2026 KruxSYS · <a href="https://kruxsys.com/projects/plexdio/">kruxsys.com/projects/plexdio</a></sub>
</p>
