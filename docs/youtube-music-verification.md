<!-- Copy of .pipeline/ytm-verify-report.md. The logs and screenshots it names are in the pipeline workspace (/work/projects/plexmusicplayer/.pipeline/), not in this repository. -->

# YouTube Music in Plexdio — independent end-to-end verification

Date: 2026-12-14. Code verified: **1d52c08** (main). Evidence paths are relative to
`/work/projects/plexmusicplayer/.pipeline/`; screenshots are in `screenshots/ytm/`.

**Result: PASS.** The clean run found **two test failures**. Both were traced and fixed in
**1d52c08**. One was a real, low-likelihood product defect; the other was a test timing issue.
After the fixes, everything below passes. No release, version bump or publish was done.

## 1. Clean build, tests, clippy

| Check | Result | Evidence |
|---|---|---|
| `cargo build --release -p plexdio`, fresh `CARGO_TARGET_DIR=/work/build/verify-target` | **PASS** at 463a099 (first clean build) and again at 1d52c08 | `ytm-verify-build-run1.log`, `ytm-verify-build.log` |
| `cargo test --workspace` (clean target, `--no-fail-fast`) | **PASS** at 1d52c08: 388 passed, 0 failed, 4 ignored (live-network tests) | `ytm-verify-test.log` |
| `cargo clippy --workspace --all-targets -- -D warnings` | **PASS** (exit 0, no warnings) at 1d52c08 | `ytm-verify-clippy.log` |

**Failures found on the way (fixed in 1d52c08):**

1. **`audio::engine::tests::youtube::a_mixed_queue_plays_plex_and_youtube_in_order`** failed in
   the first clean run (`ytm-verify-test-run1-failed.log`): `/player` was called 2 times, the
   test expected 1. The songs still played in order.
   - Cause: the test sink decodes instantly, so a 3 s Plex song could end before the next YouTube
     song's prefetch had finished resolving it. The engine then opened the song itself and
     resolved it a second time.
   - In real time the prefetch has the whole previous song, so this is a test timing issue; the
     worst real-world effect is one redundant `/player` call.
   - Fix: the test waits for the prefetch as playback would. 30 of 30 runs pass
     (`ytm-verify-flake.log`).
2. **`ytm_tab::clearing_the_cache_wipes_youtube_pages_covers_and_catalog`** failed in the second
   run (`ytm-verify-test-run2-failed.log`). Cached songs were left in `ytm.sqlite` after Clear,
   in 6 of 10 runs of that test.
   - Cause (**a real defect**): the `ytm.sqlite` connection had no busy timeout, and Clear
     ignored errors. A Clear that met another connection's write got SQLITE_BUSY and silently
     did nothing.
   - In the shipped app only the YouTube worker opens that file, so it was unlikely there, but
     possible.
   - Fix: a 10 s busy timeout like the library database, and Clear runs in one transaction and
     logs a failure. 15 of 15 runs pass (`ytm-verify-flake2.log`; the pre-fix 6-of-10 result was
     observed in the same loop before the fix and is not kept in that file).
   - The test also now presses Clear from Settings, as a user does.

## 2. Fresh Linux run (Xvfb :77, release binaries, mockplex with the mock InnerTube, new `PLEXDIO_HOME`)

| # | Criterion | Result | Evidence |
|---|---|---|---|
| a | Toggle off (fresh config): no YouTube tab, zero InnerTube requests after ~30 s of use | **PASS**. 31 s of browsing, search and Plex playback: 50 requests to mockplex, **0** to `/youtubei/` or `/ytm/`; no YouTube entry in the sidebar | `ytm-verify-a-requests-off.log`; `verify-a-off-home.png` |
| b | Toggle on → "Signed out" card → paste sign-in with the mock cookie → "Signed in as …" | **PASS**. The card read "Signed out"; after the paste dialog it read "Signed in as Mock Listener" | `verify-b-signed-out.png`, `verify-b-paste-dialog.png`, `verify-b-signed-in.png` |
| c | YouTube tab, wide and touch: Home, Songs, Albums, Artists, Playlists in Plexdio's layout, plus an album page | **PASS**. Library cards and grids, the track table for liked songs (all 6, so the continuation page loaded), detail page for the album | Wide: `verify-c-wide-{home,songs,albums,artists,playlists,album}.png`. Touch (412×915, "YouTube" in the tab bar): `verify-c-touch-{home,songs,albums,artists,playlists,album}.png` |
| d | Merge: a Plex playlist with a YouTube song plays in order; the queue goes Plex → YouTube → Plex | **PASS**. Harbour Lights (YouTube, labelled) added to the Plex playlist "Evening Mix" and dragged to row 2. Play: Low Orbit (Plex) → Harbour Lights (YouTube, playing, no rating stars) → Copper Sky (Plex). Request order in mockplex: Plex part, `/youtubei/v1/player`, `/ytm/videoplayback/ytMockSong1`, Plex parts | `verify-d-merged-playlist.png`, `verify-d-queue-yt-playing.png`, `verify-d-queue-plex-after.png`, `ytm-verify-d-order.log` |
| e | Cache: the second play of a YouTube song makes no `/player` call; Clear wipes `ytm.sqlite` | **PASS**. Second play of Harbour Lights (app log: `playing Harbour Lights — Neon Harbour (youtube)`): `POST /youtubei/v1/player` 1 → 1 and stream requests 1 → 1. The only request during the replay was a Plex timeline "stopped". The whole session's log has exactly one `POST /youtubei/v1/player` (line 71) and one `GET /ytm/videoplayback/ytMockSong1 itag=140` (line 72). Clear: `ytm.sqlite` went from 6 pages and 9 songs to 0 and 0; log: `youtube cache cleared (12 cover files)`, `youtube page cache cleared` | `ytm-verify-e-cache.log`, `ytm-verify-e-clear.log`, `verify-e-second-play.png`, `verify-e-after-clear.png` |
| f | Expiry: mockplex restarted with `--ytm-expired` → "Sign in again" banner | **PASS**. Banner "Your YouTube Music sign-in has expired. Sign in again"; Settings card "Sign-in expired"; the link opens the sign-in dialog | `verify-f-expired-banner.png`, `verify-f-settings-expired.png`, `verify-f-sign-in-again-opens-dialog.png` |
| g | The cookie is absent from the logs | **PASS**. `grep -cE 'mock-sapisid\|mock-sid\|mock-hsid\|LOGIN_INFO=mock\|SAPISIDHASH'`: the app log **0**, the app's stdout **0**. The cookie exists only in `config/plexdio-ytm.secret` (mode 600). The 2 hits in mockplex's log are mockplex's own startup line advertising its fixture cookie, not a request | `ytm-verify-g-secrets.log` |

The full mockplex request log of the run is `ytm-verify-mock-requests.log`.

On "Loading…" in the first pass of (c): it was taken while the full test suite was running
(load average about 55); every request in it had been answered. In the run above, with the
machine quiet, every tab loaded within 2.5 s. Search results also appeared within 1 s without
any input, so results repaint the UI by themselves.

## 3. No new crates; untouched paths

| Check | Result | Evidence |
|---|---|---|
| `git diff 0e2f3a9 -- Cargo.lock` (0e2f3a9 = the commit before M1) | **PASS**: empty (0 bytes) | `ytm-verify-unchanged.log` |
| `site/`, `compose.yaml`, `service.json` unchanged since 0e2f3a9 | **PASS**: no diff, no commits touching them | `ytm-verify-unchanged.log` |
| `dist/` unchanged | **PASS**: all files dated 2026-12-11; `sha256sum -c SHA256SUMS` OK; byte-identical to `releases/downloads/0.2.5/` | `ytm-verify-unchanged.log` |

## Not verified

- **A live Google sign-in and live streaming with a real account.** Only anonymous use was run
  against real YouTube (M1 probe and the ignored live tests): pages, search, and a song
  resolved, downloaded and decoded. All signed-in behaviour was verified against the mock only.
- **The Android web view sign-in on a device or emulator.** It was compiled (Java checked with
  javac, the Rust crate built for x86_64) but never run.
- **The yt-dlp fallback.** yt-dlp is not installed in the sandbox, so that branch never ran.
- Real audio output of YouTube songs (decoded in tests, not listened to).
