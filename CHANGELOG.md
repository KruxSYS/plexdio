# Changelog

All notable changes to Plexdio are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions follow
[Semantic Versioning](https://semver.org/). The version itself lives in one place: `[workspace.package]
version` in `Cargo.toml`.

`./build.sh release` copies the section of the version it builds into the release notes. It refuses to
build a version that has no `## [x.y.z] - YYYY-MM-DD` section here.

## [Unreleased]

## [0.7.0] - 2026-12-31

Playlists on this device that mix Plex and YouTube Music songs, and downloads that survive a library
switch. For Windows, Linux and Android.

### Added

- **Playlists on this device**, mixing Plex and YouTube Music songs in one order. *New playlist* now
  asks where it goes: *On this device* or *Plex server*. A playlist on this device can be created,
  edited and played without changing anything on Plex or YouTube, also offline; a YouTube song stays a
  YouTube song in it. They carry an *On this device* badge on the Playlists page, on Home and in
  search, and have their own group in every *Add to playlist* menu. Songs that can't be shown (YouTube
  Music is off, another server or library is open) are hidden, not lost. *Download* keeps their Plex
  songs. They are only on this device: the
  [guide](https://github.com/KruxSYS/plexdio/blob/main/docs/youtube-music.md#playlists-on-this-device)
  says where the file is and how to back it up.

### Changed

- **Adding a whole YouTube playlist** takes all of it: songs not loaded yet are fetched first, and if
  that fails, the message says how many were added. Before, only the songs loaded so far were added.

### Fixed

- **Dragging a playlist's songs into a new order by touch** did nothing when the finger was lifted
  (Android, and `--touch` with a touchscreen).
- Opening another library of the same server deleted the downloads of the first one, and *Remove all* in Settings deleted those of every library on the server. Each library now keeps its own.
- Casting a queue with YouTube songs sent their ids to the Plex server, which can't know them. The other player now gets the Plex songs, starting at the next one if a YouTube song was chosen; the whole queue is there again when playback returns to this device.
- On a phone held sideways, a song's ••• menu was higher than the screen and its first entries, *Add to playlist* among them, could not be reached. It scrolls now.
- While an empty Plex library was open, the YouTube Music tab only said that the library is empty. It works now, and so do playlists on this device.
- After switching libraries, YouTube Music's Home stayed blank until the next start.
- The hint on an empty playlist showed a box instead of a character on phones.

## [0.6.0] - 2026-12-16

YouTube Music remembers what you played and suggests more. For Windows, Linux and Android.

### Added

- **Recently played** at the top of the YouTube Music tab: the last 30 YouTube Music songs you
  played, newest first, kept across restarts. Click one to play the list from there.
- **Suggestions from what you are playing.** Under it, "Because you played “…”" follows the YouTube
  Music song playing (or the last one you played): a 50-song **mix** based on it, with **Play mix**
  and **Save mix as playlist**, followed by YouTube Music's related shelves for that song ("You
  might also like", recommended playlists, similar artists). Still no account needed.

## [0.5.1] - 2026-12-16

YouTube Music plays again after the first song. For Windows, Linux and Android.

### Fixed

- **YouTube Music stopped after one song** with "5 songs in a row could not be played … youtube
  download: HTTP 403". YouTube changed its servers: song streams now answer 403 after the first
  megabyte unless the request carries the visitor id in its body as well as in its header, and one of
  the three stream clients (Android VR) now needs a token Plexdio can't make. The visitor id is sent
  in both places, that client is gone, and a stream refused mid-song now switches to the other client
  and carries on from where it stopped (the refusing client goes last for half an hour) instead of
  asking the same one again.

## [0.5.0] - 2026-12-15

YouTube Music without an account. For Windows, Linux and Android.

### Removed

- **The YouTube Music sign-in.** It kept expiring, so YouTube Music now works without an account:
  Home, search, album, artist and playlist pages and playback, all anonymous. The library pages
  that needed an account (liked songs, saved albums and artists, your playlists) are gone with it,
  as are the paste dialog, Android's in-app Google sign-in and the expired-sign-in banner. A cookie
  saved by 0.4.x is deleted at start-up, and on Android the sign-in page's Google session is
  cleared.

## [0.4.2] - 2026-12-15

A YouTube Music sign-in that stays signed in. For Windows, Linux and Android.

### Fixed

- **The YouTube Music sign-in no longer expires after about an hour.** Plexdio now renews the
  session every 10 minutes, as Google asks its own pages to (it used to wait 45). It also renews it
  at start-up, after a new sign-in and after the computer slept. Renewed cookies were lost when
  Google answered through a redirect; every step is now kept.
- **A restart no longer brings back an old sign-in (Windows).** A cookie bigger than Credential
  Manager's 2560-byte limit went to the encrypted fallback file, but the older copy in Credential
  Manager stayed and was the one read at start-up. Now the newer copy wins and the other is removed.
  Plexdio saves the renewed cookie itself, also when YouTube Music stops.
- **Only YouTube's own cookies go into the sign-in.** Cookies from anonymous requests and from
  other domains no longer mix into it, and a 401 on a request without the cookie is no longer
  taken for a lost sign-in.
- **Expiry is decided only after two refresh rounds both fail.** The log now says why, naming the
  renewed cookies but never their values. If Google rejected the session because the browser it
  was copied from used it again, the banner says so.

### Changed

- **Copy the cookie from a private window.** The sign-in dialog now says to copy it from a private
  (incognito) window and to close that window afterwards. An open browser keeps renewing the same
  session, and Google then stops accepting the copy in Plexdio.

## [0.4.1] - 2026-12-15

Two YouTube Music fixes. For Windows, Linux and Android.

### Fixed

- **The YouTube Music sign-in lasts.** Google renews a signed-in session's cookies as it is used;
  Plexdio used to ignore that and kept sending the cookie you pasted, so the sign-in soon looked
  expired. It now keeps every renewed cookie (saved in the secure store, at most once a minute),
  and refreshes the session itself at start-up and about every 45 minutes while it runs. One
  signed-out answer no longer ends the sign-in: Plexdio refreshes and checks again first, and
  network errors or YouTube outages never sign you out. On Android, the in-app sign-in's session
  is kept in step and is checked before the sign-in is declared expired.
- **The end time shows for every YouTube Music song.** Songs listed without a length (queue,
  radio and Home entries) showed a blank or 0:00 end time. The length now comes from the stream
  YouTube hands out, or from the audio itself, and the timeline, the queue and the system media
  controls update as soon as it is known.

## [0.4.0] - 2026-12-15

More YouTube Music, and tabs that remember where you were. For Windows, Linux and Android.

### Added

- **YouTube Music stream quality** (Settings → YouTube Music): High (Auto), about 128 kb/s, as
  before, or Low, about 48 kb/s, to save data. It applies from the next song. There is no
  in-between setting because YouTube offers no stream in between to these apps.
- **Install yt-dlp** (Settings → YouTube Music, Windows and Linux). One click downloads the
  official yt-dlp from its GitHub releases, checks it against the published checksums, and keeps
  it in Plexdio's settings folder. The row shows the version, and the button becomes **Update
  yt-dlp**. Plexdio uses this copy first when YouTube changes how songs stream, then one on your
  PATH.
- **YouTube Music on Home.** With YouTube Music on, Home shows a row of its quick picks and
  shelves. Cards open or play just as they do in the YouTube Music tab. The row loads in the
  background and never holds up your Plex Home.
- **Tabs remember their place.** Switch from an album open in Library to Home and back, and the
  album is still open where you left it, scrolled where it was, with Back still working. This
  works in every tab, YouTube Music included, on desktop and Android. Clicking the tab you are
  already on still takes you to its start.

### Fixed

- **Pasting a long sign-in no longer stretches the YouTube Music sign-in box.** A cURL command or
  cookie of any length now wraps and scrolls inside a box of fixed size. The dialog stays within
  the window, with its buttons in view.
- **Pages opened from Home stay under Home** in the sidebar and tab bar, instead of lighting up
  Library or Playlists.
- With trace logging turned on (`PLEXDIO_LOG=trace`), the network library no longer writes whole
  requests, YouTube cookie included, to the log.

## [0.3.1] - 2026-12-15

A tidy YouTube Music search. Windows only; Linux and Android stay on 0.3.0.

### Fixed

- **YouTube Music search results are laid out properly again.** YouTube changed how it sends
  search results, and every song showed up as its own one-row list numbered 1, with albums and
  playlists scattered in between and lengths of 0:00. Results now show the top result, then one
  list of songs, then albums, artists and playlists. Songs whose length YouTube doesn't send show
  no length instead of 0:00, and podcast episodes are left out.

## [0.3.0] - 2026-12-14

YouTube Music, as an optional tab next to your Plex library.

### Added

- **YouTube Music, optional and off by default** (Settings → YouTube Music). A YouTube Music tab
  with Home, liked songs, albums, artists, playlists and search, in Plexdio's own library layout.
  YouTube songs play in the same queue as Plex songs, through the same audio and artwork caches.
  Sign in by pasting your browser's music.youtube.com headers, cookie or "Copy as cURL" (desktop),
  or with Google's sign-in page in the app (Android). The sign-in is kept in the secure store,
  never logged, and an expired one asks to be renewed.
- **YouTube songs in Plex playlists.** Adding one to a Plex playlist adds the matching Plex track
  when there surely is one; otherwise the song is kept on this device and shown in the playlist,
  labelled YouTube. YouTube playlists are listed on the Playlists page.
- How to sign in, what is cached and the limits: the
  [YouTube Music guide](https://github.com/KruxSYS/plexdio/blob/main/docs/youtube-music.md). A live
  sign-in with a real Google account has not been tested yet.

### Fixed

- **Touch layout:** a banner no longer widens the page and pushes two-column grids off the screen.
  The action sheet closes after choosing a playlist from its *Add to playlist* submenu. *Track info*
  fits the screen.
- Artist pages say "1 album", not "1 albums".

## [0.2.5] - 2026-12-11

Steady covers in big windows, and flicks that coast on Android.

### Fixed

- **Album covers no longer flicker while scrolling in a large window** (Windows and Linux).
  Plexdio kept at most 96 covers in memory and, when it went over, dropped the oldest down to
  72, even ones on screen. A maximised grid on a wide monitor shows more than that (about 75
  at 2800×1400), so covers kept flashing back to placeholders and reloading. Covers on screen
  are never dropped now.
- **Android: a flick on a horizontal row keeps it moving** after you lift your finger, like
  the page itself, instead of stopping dead.

## [0.2.4] - 2026-12-11

Smooth scrolling in a maximised window, and silent play.

### Added

- **Silent play** (Settings → Playback): Plexdio tells your Plex server nothing about what
  you play, so it does not fill your Plex history, play counts or the server's Now Playing.
  Switching it on mid-song clears that song from Now Playing at once. Plexdio's own play
  counts (Most played, shuffle) still update.

### Fixed

- **Scrolling long lists in a maximised window is smooth** (Windows and Linux). The window
  is now drawn on all processor cores instead of one: scrolling the album grid at
  2560×1440 went from about 8 to 30 frames a second on a 4-thread PC, and to 70+ on bigger
  ones.
- **The mini-player opens at its normal size from a maximised window**, instead of as a huge
  window. Leaving the mini-player maximises the window again. The maximised size is no longer
  saved as the normal window size.
- **Android: swiping up or down on Home's card rows scrolls the page.** Before, a row took
  every swipe that started on it, so the page only scrolled from the gaps between rows. A
  sideways swipe still scrolls the row it starts on, and the first swipe after launch works
  too.

## [0.2.3] - 2026-12-05

One broken song no longer stops all playback.

### Fixed

- **One broken song no longer stops all playback.** A song that fails with "unsupported or
  corrupt audio … no suitable format reader found" is now skipped. The banner names the
  skipped song, and playback stops only after five failures in a row. Afterwards Play, Next,
  Prev and new playlists work normally. See [docs/troubleshooting.md](docs/troubleshooting.md).
- **Transcoded songs no longer break each other.** Each song gets its own Plex transcode
  session instead of one shared by all, and a failed transcode is stopped on the server.
  Before, one stuck transcode could make every later song fail until a restart.
- **Error pages are no longer cached as songs.** An empty or HTML response from the server is
  not kept in the audio cache, and a cached file that will not decode is downloaded again.
  Downloads for offline play are never deleted automatically.
- **AIFF, WMA, APE, WavPack, DSD and Matroska play** through the server's MP3 transcoder,
  like Opus; offline downloads of these are saved as MP3. An original file that still will
  not open is retried once through the transcoder.
- **Long error messages wrap** inside the window instead of running off its right edge.
- A refused request (HTTP 4xx) fails a song at once instead of after six retries.
- A failed probe logs where the bytes came from and their first 16 bytes in hex.

## [0.2.2] - 2026-12-04

The volume control reaches quiet levels.

### Fixed

- **Volume goes low enough.** The slider used to set the gain linearly, so every quiet level sat
  in its bottom few pixels. It now follows a perceptual curve: halfway is about -18 dB, 10 % is
  -60 dB, and 0 is still silence. Your saved volume is converted on first start, so playback
  stays as loud as before.

### Changed

- **Wider volume slider** in the player bar (140 px on wide windows, 100 px otherwise, up from 90
  and 64) and in the mini-player (88 px, up from 64).
- **Scroll over the volume slider** to change it in 2 % steps; hovering it shows the level.

## [0.2.1] - 2026-12-02

Android is smoother and no longer hangs after being swiped away. OpenGL ES rendering comes with an
automatic CPU fallback, and the CPU path is faster.

### Changed

- **Android draws with OpenGL ES** (egui_glow) by default. This is not yet measured on real
  hardware: on the test emulator, whose GPU runs on the CPU, GL was no faster.
  - The CPU rasteriser takes over automatically if GL cannot start, cannot make a surface on
    resume, or keeps failing.
  - `--ez plexdio_cpu true` forces the CPU path.
- **The CPU path is faster.** On the test emulator, scrolling the album grid went from 62 to
  43–48 ms per frame and the track list from 49 to 35–36 ms. The changes:
  - a direct window buffer instead of a new 10 MB buffer and a per-pixel swizzle each frame;
  - the per-frame crates built at opt-level 3;
  - no primitive cache while scrolling;
  - at most four artwork uploads per frame.

  Details are in `docs/android-perf.md`.
- **Fewer repaints.** An idle screen draws nothing. While music plays, the touch mini bar redraws
  once a second instead of four times. A playback error no longer redraws every frame.
- **Swiping Plexdio away from Recents now stops playback and quits.** Use Home or Back to keep
  listening. The next launch restores the queue, paused.

### Added

- `--ez plexdio_profile true` launch extra: frame and lifecycle timings in logcat. Resume-to-first-frame is broken down
  into surface creation, first UI pass, first render and swap.
- `tools/android-perf.sh`: scripted scroll, idle, Home, app switch, Back and swipe-away runs.

### Fixed

- **Android: swipe-away while playing hung the app.** The main thread blocked in `onDestroy`, the
  media controls stopped working, and reopening the app showed the splash screen forever.
- **Android: system font-size or locale changes recreated the activity**, which ran into the same
  hang.
- **Android: the session (queue and position) is saved when the app goes to the background**, so a
  process the system kills there resumes where it was.

## [0.2.0] - 2026-12-02

Plexdio now runs on Linux and Android as well as Windows. All three are on the
[download page](https://plexdio.kruxsys.com/download).

### Added

- **Plexdio for Linux (x86_64).** A tarball with the binary, a `.desktop` entry, an icon and an
  `install.sh` / `install.sh --uninstall` pair. Runs on glibc 2.30+, X11 and Wayland, and plays
  through ALSA (PipeWire/PulseAudio included through their ALSA plugin). Single instance (a second
  launch raises the running window) and "Start with system" through XDG autostart. No tray, no
  self-update and no portable mode; closing the window quits.
- **Plexdio for Android (8.0+).** A signed APK with `arm64-v8a` and `x86_64` libraries. Sign in with
  the Plex PIN flow (the browser opens through an Intent), browse, search with the on-screen
  keyboard, and play with a foreground media session: notification, lock-screen and headset
  controls, audio focus, headphone-unplug pause, and playback with the screen off. Back closes
  sheets and pages, then leaves the task with the music still playing; signing out stops the service.
  No tray, mini-player, Discord, autostart or self-update. Release APKs are signed with Plexdio's own
  key (certificate SHA-256 `29:FB:B4:F5:BB:4F:09:26:C9:C2:CE:13:67:EF:EF:23:7E:38:07:5D:51:67:B5:18:F4:E5:A6:E2:66:E0:CD:51`),
  so later versions install over this one.
- **Touch-first layout** for phones and tablets: bottom navigation (a rail in landscape), mini bar
  and Now Playing/Queue/Lyrics sheets, 64 dp rows, 48 dp targets, ⋮ action sheets, long-press
  multi-select and playlist Edit mode with drag handles. Android always uses it; `--touch` /
  `PLEXDIO_TOUCH=1` enables it on the desktop for development.
- **Downloads:** the website offers the Linux tarball and the Android APK next to the Windows installer
  and portable zip, each with its SHA-256 and a verify command.
- **Build:** `./build.sh linux`, `./build.sh android` and `./build.sh all`; `./build.sh release` now
  builds and publishes all four packages;
  `tools/setup-android.sh` installs the pinned SDK, NDK, Rust targets and cargo-ndk. APK signing
  reads `PLEXDIO_KEYSTORE`, `PLEXDIO_KEYSTORE_PASS`, `PLEXDIO_KEY_ALIAS` and `PLEXDIO_KEY_PASS`.
- A headless touch-layout test that renders every touch screen at 412×915 and 915×412 and fails on
  any target under 48 dp.

### Changed

- Platform features are selected per OS (`platform::caps`): Settings hides tray, autostart, Discord,
  mini-player and update rows where the platform cannot honour them, and About names the platform's
  install mode.
- On Linux and Android the Plex sign-in token is a file only the user can read (mode 0600); on
  Windows it is still the Credential Manager with the DPAPI file fallback.
- The Linux development build now plays through ALSA instead of a null sink. Windows behaviour and
  the release exe's imports are unchanged.

## [0.1.0] - 2026-11-25

The first release published on [plexdio.kruxsys.com](https://plexdio.kruxsys.com). Plexdio is in development:
it has been tested against its own mock Plex server, never a real Plex server.

### Added

- **Installer and portable zip.** Plexdio now ships as an installer (per-user, no admin rights, Start menu
  shortcut, uninstaller, silent updates) and as a portable zip that keeps its settings and caches in a `Data`
  folder next to `plexdio.exe`.
- **Update checks.** Plexdio checks plexdio.kruxsys.com once a day for a new version (Settings → About, on by
  default) and can update itself: the installed copy runs the new installer silently, the portable copy swaps its
  exe. Every download is checked against its SHA-256 before anything is installed.
- Sign-in with the Plex PIN flow; the token is kept in the Windows Credential Manager.
- Offline-first library cache with full and delta sync, Home with Made for you mixes, instant search.
- Gapless playback, crossfade, ReplayGain/loudness normalisation and a 10-band equaliser.
- Lyrics, radio and autoplay, playlist editing, multi-select, downloads for offline listening and a mini-player.
- A now-playing visualiser with nine retro looks, and Ride, a game on the song that is playing.
- Cast to other Plex players (experimental).
