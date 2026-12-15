# YouTube Music in Plexdio

Plexdio can show YouTube Music as a tab next to your Plex library. YouTube songs play in the
same queue as Plex songs and can be added to your Plex playlists. **It is off by default**: with it
off there is no tab, no badge, no background thread and no request to YouTube at all.

![The YouTube Music tab: shelves of songs, albums and playlists in Plexdio's own layout](youtube-music.png)

> **What has and hasn't been tested.** Everything below was tested against Plexdio's mock server
> (`mockplex`, which also mocks YouTube Music's InnerTube API). Against the real YouTube Music, only
> **anonymous** use was tried, on 2026-12-14: home, search, album, artist and playlist pages
> loaded, and songs resolved to a stream that downloaded and decoded (a 3:46 song, 3.67 MB, in
> 0.7 s). **A live Google sign-in and live streaming with a real account were not verified.**
> Your library, liked songs and playlists come from the same API calls in the mock, but have
> never been checked against a real account.

## Turning it on

Settings → **YouTube Music** → switch on *YouTube Music*. A **YouTube Music** entry appears in the
sidebar (on phones, a **YouTube** tab in the bottom bar). Switching it off again removes the tab,
stops the worker, and takes you back to Home if you were on a YouTube page.

The tab has **Home**, **Songs** (your liked songs), **Albums**, **Artists**, **Playlists** and a
search field. Albums, artists and playlists open in Plexdio's normal album, artist and playlist
pages. Home and search work without signing in; the library tabs ask you to sign in.

## Signing in

Google doesn't let apps like Plexdio sign in to YouTube Music with an ordinary account login, so
Plexdio reuses the session of your web browser.

**Windows and Linux: paste from the browser.** Settings → YouTube Music → **Sign in**:

1. Open a **private window** (Firefox: Ctrl+Shift+P, Chrome: Ctrl+Shift+N), go to
   music.youtube.com and sign in.
2. Open the developer tools (F12), go to **Network**, and click something on the page.
3. Right-click a request to `music.youtube.com` (`browse` works) and copy its **request headers**,
   or use **Copy as cURL**.
4. Paste it into the dialog and press **Sign in**. Then **close the private window** and don't use
   it again.

Why a private window: a browser keeps renewing its YouTube session (every ten minutes or so) while
it is open, and then Google stops accepting the copy in Plexdio. A private window that is closed
straight away leaves Plexdio the only one using the session. yt-dlp gives the same advice for its
cookies.

The box takes any of: the raw `Cookie` value, a block of request headers (Firefox or Chrome
style), or a whole `curl …` command. Plexdio keeps only the cookie, and checks it with YouTube
(`account/account_menu`) before saving it; Settings then shows *Signed in as <your name>*.

![The sign-in dialog](youtube-music-sign-in.png)

**Android: sign in with Google.** **Sign in** opens Google's own sign-in page in a web view inside
the app. When you have signed in, Plexdio takes the music.youtube.com cookie and closes the page.
Google sometimes refuses sign-ins inside apps ("this browser or app may not be secure"). If that
happens, use the paste method from a computer instead: the Android dialog has it too. (The Android
sign-in page was built and compiled but not run on a device or emulator.)

### Where the sign-in is kept

The cookie is a password to your Google account, and is treated like the Plex token:

- **Windows:** the Windows Credential Manager (entry `plexdio-ytm`). Credential Manager holds at
  most 2560 bytes, and a YouTube cookie is often bigger: those go to a DPAPI-encrypted file
  (`plexdio-ytm.dpapi` in the settings folder) instead, and the Credential Manager entry is
  removed, so an older copy is never read back.
- **Linux:** `~/.config/Plexdio/plexdio-ytm.secret`, readable only by you (mode 0600, not
  encrypted).
- **Android:** the app's private storage.

It is only ever sent to YouTube, and never written to the log. Signed-in requests carry the cookie
and the matching `SAPISIDHASH` authorisation, as the YouTube Music website does. **Sign out**
deletes it (on Android it also forgets the sign-in page's own session).

### The sign-in refreshes itself

Google renews a signed-in session's cookies (`__Secure-*PSIDTS`, `SIDCC`, …) through `Set-Cookie`
as the session is used, and stops accepting the old ones after a while. Plexdio works like a
browser tab here:

- **Every 10 minutes** it refreshes the session the way a YouTube page does (`POST
  accounts.youtube.com/RotateCookies`, then a signed-in account check). Google's answer says how
  often to do it (`identity.hfcr`, 600 s today); a shorter period is followed.
- It also refreshes at start-up, right after a new sign-in, and before the first YouTube request
  after the computer slept (it compares the wall clock, not only the running time).
- Redirects of the refresh are followed one by one, so no renewed cookie is lost on the way.
- `Set-Cookie` is taken only from answers to signed-in requests, and only for youtube.com: replaced
  by name (duplicates too), deleted ones dropped, `SAPISID` always kept.
- The worker saves the renewed cookie to the secure store itself: right after each refresh, at
  most every 30 seconds otherwise, and when YouTube Music stops. A new sign-in always wins over a
  save still under way.
- A failed refresh doesn't sign you out. The next try waits a minute, then two, and so on up to the
  refresh interval. On Android the renewed cookie is also written back to the in-app sign-in's
  WebView.

### When the sign-in expires

A single signed-out answer is not trusted: Plexdio refreshes the session and checks it again
5 seconds later, and only two signed-out rounds in a row count. Network errors and YouTube outages
never count. On Android it also re-reads the in-app sign-in's session silently and uses that if it
still works. Only when all of that fails does Plexdio show *Your YouTube Music sign-in has expired*
with a **Sign in again** link, and Settings shows *Sign-in expired*. Sign in again the same way.
Home and search keep working meanwhile. If a later refresh works after all, the banner goes away.

If Google rejected the session itself (it answers the refresh with 403), the banner adds that the
browser session was probably used again. Copy the cookie from a private window and close it.

**What the log shows** (`plexdio.log`; names only, never values, with the `__Secure-` prefix
left out):

```
youtube: refresh (interval): RotateCookies 200 (1 hop), rotated 3PSIDTS, SIDCC; hfcr 600 s; 10m00s since the last rotation; account ok; next in 10m00s; cookie 2873 bytes, 24 cookies
youtube: signed out because two refresh rounds 5s apart both ended signed out (account_menu: logged_in=0; then account_menu: logged_in=0); RotateCookies 403, then 403 (Google rejected the session: probably used again in the browser it was copied from); last successful rotation 1h04m ago
```

`RotateCookies 401` means the cookie holds no session, and `403` means Google refused the session.
`rotated nothing` after a `200` means Google renewed nothing that time. If the sign-in still
expires, these lines (they contain no secrets) are what to look at.

## Playing

A YouTube song is resolved to a stream when it starts playing, not before: stream addresses
expire after a few hours. Plexdio asks YouTube for a plain AAC stream that its decoder already
plays, and downloads it in 1 MiB pieces. One long request is
throttled to about twice real time; pieces download at full speed. A song that can't be streamed
is skipped with the usual banner, like a broken Plex file.

### Stream quality

Settings → YouTube Music → **Stream quality** picks the stream. It applies from the next song that
starts; songs already in the audio cache play as cached.

| Setting | Stream | Bitrate |
|---|---|---|
| **High (Auto)** (default) | itag 140, AAC-LC | about 128 kb/s |
| **Low** | itag 139, HE-AAC | about 48 kb/s |

If the preferred stream isn't offered, Plexdio takes the closest AAC stream there is (the highest
bitrate for High, the lowest for Low). There is **no "Normal" tier**: the clients Plexdio can use
offer only these two AAC streams (the 256 kb/s itag 141 is for YouTube Premium apps, and the Opus
streams need a decoder Plexdio doesn't have), so a third setting would play the same thing as one
of these. Low uses about a third of the data, but sounds noticeably duller: Plexdio's decoder
plays HE-AAC's core layer, which carries frequencies up to about 11 kHz.

### The client table (when YouTube breaks streams)

Most YouTube apps need a JavaScript challenge solver and a "PO token" before YouTube hands out
audio. A few of YouTube's own apps don't, and Plexdio asks as them, in order: **visionOS**,
**iOS Producer** and **Android VR**. They are listed in `CLIENTS` in
[`crates/plexdio/src/ytm/stream.rs`](../crates/plexdio/src/ytm/stream.rs), **the one place to
update** when YouTube stops serving one of them. yt-dlp's `extractor/youtube/_base.py`
(`INNERTUBE_CLIENTS`) is the reference: entries with `REQUIRE_JS_PLAYER: False` and no HTTPS
`GVS_PO_TOKEN_POLICY`. `tools/ytm/probe.py` checks each client against the live service. All
three returned a working stream in the 2026-12-14 probe, once a visitor id was sent. Without a
visitor id YouTube answers "Sign in to confirm you're not a bot", so Plexdio fetches one first.

### yt-dlp as a fallback (Windows and Linux)

If none of the clients works and yt-dlp is available, Plexdio asks it for the stream
(`yt-dlp -f 140/bestaudio[ext=m4a] -g`, or `-f 139/worstaudio[ext=m4a]/bestaudio[ext=m4a]` on
Low). It runs the copy Plexdio installed first, then a `yt-dlp` on your PATH. Android has no
fallback.

**Install yt-dlp / Update yt-dlp** (Settings → YouTube Music, Windows and Linux) downloads the
official standalone binary from the latest yt-dlp release on GitHub
(`github.com/yt-dlp/yt-dlp/releases/latest`): `yt-dlp.exe` on Windows, `yt-dlp_linux` on Linux.
It checks the file against the release's `SHA2-256SUMS` before keeping it, so a bad or
tampered download is thrown away. On Linux it is made executable. The row shows the progress,
the result and the version (`yt-dlp --version`); once installed, the button reads **Update
yt-dlp** and fetches the latest release again. The binary goes in a `bin` folder in Plexdio's
settings folder:

| Install | yt-dlp is kept in |
|---|---|
| Windows (installed or standalone exe) | `%APPDATA%\Plexdio\bin\yt-dlp.exe` |
| Windows portable | `<Plexdio folder>\Data\config\bin\yt-dlp.exe` |
| Linux | `~/.config/Plexdio/bin/yt-dlp` |
| `PLEXDIO_HOME` set | `$PLEXDIO_HOME/config/bin/yt-dlp` |

Delete that file to uninstall it. Plexdio never runs or updates yt-dlp on its own; it is only used
for songs the client table can't stream.

## Caching

YouTube Music uses the same cache settings as Plex:

- **Songs** go into the audio cache (Settings → Storage → *Cache streamed audio* and *Audio cache
  size*): `<cache>/audio/<id>_yt-<videoId>_m4a.audio`. The size limit and "least recently played
  go first" apply to them like to Plex songs, and played-again songs come from the cache without
  asking YouTube. With the audio cache off, they stream through a temporary file.
- **Covers** go into the artwork cache (*Artwork cache size* applies). They are fetched without
  any Plex headers.
- **Pages and songs seen** go into `<cache>/ytm.sqlite` (a cache of what YouTube answered).

Settings → Storage → **Clear** (library database) also empties `ytm.sqlite` and removes the
YouTube covers from the disk cache and from memory. *Clear* next to the audio cache removes the
cached songs.

`<cache>` is `%LOCALAPPDATA%\Plexdio` on Windows (`Data\cache` for the portable zip),
`~/.cache/Plexdio` on Linux, and the app's private storage on Android.

## YouTube songs in Plex playlists

![A Plex playlist with a YouTube song between Plex songs](youtube-music-playlist.png)

**Add to playlist** works on YouTube songs too:

- When the song **surely is a track in your Plex library**, that Plex track is added to the
  playlist on your server. "Surely" means: the same artist, the same title once accents and
  decorations like "(Remastered)" or "(feat. …)" are ignored, a length within 3 seconds, and only
  one such track. "Live", "Remix", "Acoustic" and similar are different recordings and never match.
- Otherwise the song is **kept on this device**, in the playlist's *overlay*. A Plex playlist can
  only hold Plex tracks, so the server never sees these songs.

The playlist page shows both merged, with the YouTube songs labelled **YouTube**, and **Play**
plays them in that order. You can remove and drag YouTube songs like the others (that only changes
the overlay); Plex songs are still edited on the server, and the YouTube songs stay where you see
them. **New playlist** from YouTube songs creates the Plex playlist (with the matched songs) plus
its overlay. Your YouTube Music playlists are listed on the Playlists page with a **YouTube**
badge; they are read-only.

### `playlist_overlay.json`

The overlay lives in `playlist_overlay.json` in the config folder: `%APPDATA%\Plexdio` on Windows
(`Data\config` for the portable zip), `~/.config/Plexdio` on Linux, the app's private storage on
Android. For each Plex server and playlist it lists the YouTube songs (title, artist, album,
length, cover and video id) and where each goes: after which Plex entries (their
`playlistItemID`s, nearest first). So a song stays put when Plex entries are added or the
playlist is re-synced. If the entry it followed is removed, it moves up behind the one before; if
none of those is left, it goes to the end.

- **Back it up** by copying the file while Plexdio is closed. It is only on this device: other
  computers and the Plex server don't have these songs.
- It is written atomically (a temporary file, then a rename). A file that can't be read is set
  aside as `playlist_overlay.json.bad` and Plexdio starts with an empty overlay.
- With YouTube Music switched off, the songs are hidden from the playlists but stay in the file;
  they come back when you switch it on again.

## Limits

YouTube songs are not Plex songs, so these Plex features don't apply to them:

- **No offline downloads.** They are cached while played, but *Download* skips them (a merged
  playlist's download button counts only its Plex songs).
- **No ratings** (no stars in menus or the player bar).
- **No radio** started from a YouTube song, album or artist.
- **Nothing is reported to Plex.** No timeline (Now Playing on the server), no scrobble, no play
  count, no local play history. The Plex song before a YouTube song is reported as stopped.
- **No lyrics** (the lyrics panel says there are none).
- **A queue restored at startup leaves out its YouTube songs** (songs kept in a Plex playlist's
  overlay are an exception: they are back as soon as the playlist is).
- The row menu of a YouTube song has Play, Play next, Add to queue, Add to playlist and Track
  info.

## For developers

- Code: `crates/plexdio/src/ytm/` (client, auth, parse, stream, catalog, matcher, overlay,
  service) and `ui/app/ytm.rs`, `ui/app/overlay.rs`, `ui/views/youtube.rs`.
- Mock: `mockplex` serves `/youtubei/v1/{browse,search,player,visitor_id,account/account_menu}`
  and `/ytm/…` streams and covers. Start Plexdio with `--ytm-url http://HOST:PORT` (or
  `PLEXDIO_YTM_URL`) and sign in with the cookie `mockplex::ytm::COOKIE` (not printed, so mock
  logs stay free of cookie values). Fault flags: `--ytm-expired`, `--ytm-bad-video ID`,
  `--ytm-no-140 ID`, `--ytm-dead-client NAME`. Session model: `--ytm-psidts-ttl SECS` (the
  `__Secure-3PSIDTS` stops signing in after SECS unless rotated), `--ytm-psidts-grace SECS` (how
  long a replaced value still works), `--ytm-rotate-redirect` (RotateCookies answers through a
  302), `--ytm-rotate-elsewhere-every SECS` (the "browser" rotates the session behind Plexdio's back).
  `PLEXDIO_YTM_REFRESH_SECS` shortens the refresh interval (at least 5 s) for such runs.
- Tests: `tests/ytm_client.rs` (includes two live tests: `cargo test -p plexdio --test
  ytm_client -- --ignored`), `ytm_session.rs` (the session model: keep-alive, recovery, restart,
  sleep, redirects, rotated elsewhere), `ytm_settings.rs`, `ytm_tab.rs`, `ytm_merge.rs`, plus unit tests in
  `ytm/*` and the engine's `youtube` tests.
- Live response samples (trimmed, redacted) for the parser tests are in
  `crates/plexdio/tests/fixtures/ytm/`; `tools/ytm/` has the probe scripts that captured them.
