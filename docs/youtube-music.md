# YouTube Music in Plexdio

Plexdio can show YouTube Music as a tab next to your Plex library. YouTube songs play in the
same queue as Plex songs and can be added to playlists, on your Plex server or
[on this device](#playlists-on-this-device). **It is off by default**: with it off there is no tab, no
background thread and no request to YouTube at all.

![The YouTube Music tab: shelves of songs, albums and playlists in Plexdio's own layout](youtube-music.png)

**No account.** Plexdio uses YouTube Music without signing in: Home, search, album, artist and
playlist pages and playback all work anonymously, and Plexdio never sends a Google cookie. (Up to
0.4.2 it could sign in with a cookie copied from the browser; that kept expiring, so it was
removed. A cookie saved by an earlier version is deleted at start-up, and on Android the old
sign-in page's Google session is cleared too.)

> **What has been tested.** Everything below was tested against Plexdio's mock server
> (`mockplex`, which also mocks YouTube Music's InnerTube API), and anonymous use against the real
> YouTube Music on 2026-12-14: home, search, album, artist and playlist pages loaded, and songs
> resolved to a stream that downloaded and decoded (a 3:46 song, 3.67 MB, in 0.7 s).

## Turning it on

Settings → **YouTube Music** → switch on *YouTube Music*. A **YouTube Music** entry appears in the
sidebar (on phones, a **YouTube** tab in the bottom bar). Switching it off again removes the tab,
stops the worker, and takes you back to Home if you were on a YouTube page.

The tab shows YouTube Music's **Home** and a search field. Albums, artists and playlists open in
Plexdio's normal album, artist and playlist pages. Without an account there are no library
pages: no liked songs, saved albums or your own YouTube playlists.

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

## Playlists on this device

![A playlist on this device: Plex songs and YouTube songs in turn](local-playlist-mixed.png)

A playlist on this device mixes Plex tracks and YouTube Music songs in one order. It is a file of
Plexdio's own: creating, editing and playing it writes nothing to Plex or YouTube.

**Making one.** *New playlist* (on the Playlists page, in every **Add to playlist** menu, and for
*Save mix as playlist*) asks for the place: **On this device** or **Plex server**. The first is
preselected when the songs include a YouTube song or the server can't be reached. *Plex server* is
greyed out while there is no connection to it.

**Adding songs.** In Add to playlist, the playlists are grouped under *On this device* and *Plex
server*. A YouTube song **stays a YouTube song** here, also when your Plex library has it (only Plex
playlists [swap it for the Plex track](#youtube-songs-in-plex-playlists)). The **+** on an album, mix or
playlist page adds all its songs in the order shown. A YouTube playlist longer than its first page
(100 songs) is loaded to its end first, up to about 6,000 songs. If a page can't be loaded, what is
there is added and the message says so: "Only the first 200 songs of “…” could be loaded." Press **+**
again to retry.

**Editing.** Rename, delete, remove and drag work as in other playlists, across both sources, without
a connection too. Each edit is saved at once; if it can't be saved, a message says so and the
playlist stays as it was.

**Songs that can't be shown** are hidden and skipped when playing. They stay in the playlist at their
exact position, also while you edit the rest, and come back once they can be shown. The page says how
many are hidden and why:

| Reason | Comes back when |
|---|---|
| YouTube Music is off | you switch it on (until then nothing is asked of YouTube, covers included) |
| on another Plex server | you open that server |
| in another library on this server | you open that library |
| no longer in your Plex library | the same track is in the library again |

**Downloads.** *Download* keeps the playlist's Plex songs offline and follows your edits. YouTube songs
are never downloaded.

### `local_playlists.json`

All playlists on this device are in one file in Plexdio's config folder:

| Install | File |
|---|---|
| Windows (installed or standalone exe) | `%APPDATA%\Plexdio\local_playlists.json` |
| Windows portable | `<Plexdio folder>\Data\config\local_playlists.json` |
| Linux | `~/.config/Plexdio/local_playlists.json` |
| Android | the app's private storage (not reachable without root) |
| `PLEXDIO_HOME` set | `$PLEXDIO_HOME/config/local_playlists.json` |

It survives restarts, re-syncs, *Clear cache*, switching servers or libraries, and signing out.

- **Back it up** by copying the file while Plexdio is closed; to restore it, put it back the same way.
  Playlists on this device are not synced and not on your server, so other devices don't have them.
  **On Android, uninstalling Plexdio (or clearing its data) deletes them**, and the app has no export.
- Plex tracks are stored by server and rating key, so a restored file works with the same Plex server.
  If the server's library was built anew, its tracks have new keys and the old entries stay hidden.
- It is written atomically (a temporary file, then a rename). A file that can't be read is set aside as
  `local_playlists.json.bad` (`.bad2`, … if there is one already), and Plexdio says so. A file from a
  **newer version** of Plexdio is left untouched, and playlists on this device can't be created or
  changed until Plexdio is updated.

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
them. **New playlist** → *Plex server* from YouTube songs creates the Plex playlist (with the
matched songs) plus its overlay. Existing playlists with an overlay stay as they are; they are not
turned into playlists on this device.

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

- **No account**, so nothing from your YouTube Music library: liked songs, saved albums and
  artists, and your own playlists are not shown, and nothing is liked or saved on YouTube.

YouTube songs are not Plex songs, so these Plex features don't apply to them:

- **No offline downloads.** They are cached while played, but *Download* skips them (a merged
  playlist's download button counts only its Plex songs).
- **No ratings** (no stars in menus or the player bar).
- **No radio** started from a YouTube song, album or artist.
- **Not cast.** Other players get their songs from the Plex server, so a mixed queue plays only its Plex
  songs there. Back on this device it is complete again.
- **Nothing is reported to Plex.** No timeline (Now Playing on the server), no scrobble, no play
  count, no local play history. The Plex song before a YouTube song is reported as stopped.
- **No lyrics** (the lyrics panel says there are none).
- **A queue restored at startup leaves out its YouTube songs** (songs in a playlist on this device or
  kept in a Plex playlist's overlay are an exception: they are back as soon as the playlist is).
- The row menu of a YouTube song has Play, Play next, Add to queue, Add to playlist and Track
  info.

## For developers

- Code: `crates/plexdio/src/ytm/` (client, parse, stream, catalog, matcher, overlay, service) and
  `ui/app/ytm.rs`, `ui/app/overlay.rs`, `ui/views/youtube.rs`. Playlists on this device:
  `local_playlists.rs` (file, edits, what a library shows) and `ui/app/local.rs`.
- Mock: `mockplex` serves `/youtubei/v1/{browse,search,player,visitor_id}` and `/ytm/…` streams
  and covers. Start Plexdio with `--ytm-url http://HOST:PORT` (or `PLEXDIO_YTM_URL`). Fault flags:
  `--ytm-bad-video ID`, `--ytm-no-140 ID`, `--ytm-dead-client NAME`. The mock still has a
  signed-in library for its own tests; its call log (`YtFaults::calls`) marks any call that carried
  a cookie, which the app's tests use to check that no call ever does.
- Tests: `tests/ytm_client.rs` (includes two live tests: `cargo test -p plexdio --test
  ytm_client -- --ignored`), `ytm_settings.rs`, `ytm_tab.rs`, `ytm_merge.rs`, `local_playlists.rs`, plus unit tests in
  `ytm/*` and the engine's `youtube` tests.
- Live response samples (trimmed, redacted) for the parser tests are in
  `crates/plexdio/tests/fixtures/ytm/`; `tools/ytm/` has the probe scripts that captured them.
