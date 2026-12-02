# Android performance

How to profile Plexdio on Android, the measurements behind the 0.2.1 performance work, and
what was changed and why.

## Profiling

Android apps cannot be given environment variables, so the frame profiler (`PLEXDIO_PROFILE`
on desktop) is switched on with a launch extra:

```sh
adb shell am start -n com.kruxsys.plexdio/.MainActivity --ez plexdio_profile true
adb logcat -s Plexdio:I
```

Every 2 s that had frames, a line like this is logged:

```
frame profile: 26.8 fps; per frame total 37.17 ms (max 50.6, 3 over 50 ms), ui 0.39, tessellate 0.14,
  fill 1.70, egui render 16.17 (24 shapes), video 0.00, present 18.78 (lock 12.40)
```

- **total**: ui + tessellate + fill + render + video + present.
- **max**: the slowest frame in the window. **over 50 ms**: how many frames took longer than 50 ms.
- **present**: showing the frame. **lock** is the part of present spent waiting for a free window
  buffer from the compositor. The baseline build did not measure that wait: softbuffer took the
  lock before the timers started.

The lifecycle is logged too, with or without the extra, as `lifecycle:` lines:
- suspend (window released, session saved)
- window created
- resume to first frame presented
- `on_exit`
- background frames (only with the extra)

`MainActivity` logs how long `onPause`, `onStop`, `onResume`, `surfaceDestroyed` and
`onDestroy` took on the main thread.

### Scripted runs

`tools/android-perf.sh OUTDIR [scenario...]` drives the emulator with `adb` and writes one
filtered logcat per scenario plus `summary.txt`. The filter is Plexdio, ActivityManager,
ActivityTaskManager, Choreographer and InputDispatcher. Each run also greps for
`ANR in`/`Input dispatching timed out` and Choreographer's `Skipped frames`.

| Scenario | What it does |
|---|---|
| `albums`, `tracks` | Library → Albums (300-album grid with artwork) or Tracks (3000 rows): 30 flings down and 15 up (`input swipe` over 250 ms each). |
| `idle` | 20 s on a static screen, nothing playing. |
| `idleplay` | 20 s on Home while a track plays (only the mini bar changes). |
| `home`, `switch` | Start playback, then 3× Home (or open Settings) and come back. Checks the media session in the background and reports resume → first frame. |
| `back` | Back at the root while playing: the app goes to the background and keeps playing. |
| `swipe` | Swipe-away from Recents while playing (`am stack remove` on the task), then relaunch. |

Set-up used for every number below:
- Emulator: Android 16, x86_64, 1080×2400 at 420 dpi, 4 vCPUs.
- Its GPU and compositor are **SwiftShader**, i.e. they run on the host CPU.
- Server: `mockplex --bind 0.0.0.0 --port 32501 --advertise 10.250.136.3 --synthetic 3000` (60 artists, 300 albums, 3000 tracks).
- APK: the release profile, signed with the release key.

## Scrolling (same emulator, same script)

Mean per-frame total over the scroll windows (≥ 5 fps), the slowest frame, frames over 50 ms,
and frames per second while scrolling.

| Build | Albums total | max | > 50 ms | fps | Tracks total | max | > 50 ms | fps |
|---|---|---|---|---|---|---|---|---|
| Baseline (0.2.0 code + profiler) | 62.4 ms | 143 ms | 153 | 14.6 | 48.6 ms | 88 ms | 115 | 18.3 |
| + opt-level 3 for the hot crates | 55.6 | 107 | 137 | 16.0 | 38.0 | 78 | 30 | 22.3 |
| + direct window surface, repaint fixes, upload cap | 48.7 | 121 | 129 | 20.4 | 36.8 | 62 | 25 | 27.1 |
| + primitive cache off (CPU path as committed) | 42.7 | 59 | 43 | 23.4 | 35.3 | 53 | 7 | 28.2 |

Stage averages, baseline → CPU path as committed:

| Stage (ms) | Albums before | Albums after | Tracks before | Tracks after |
|---|---|---|---|---|
| ui | 0.66 | 0.60 | 0.52 | 0.52 |
| tessellate | 0.17 | 0.13 | 0.19 | 0.15 |
| fill | 10.35 | 1.60 | 11.43 | 1.82 |
| render | 43.85 | 30.78 | 26.40 | 12.88 |
| present (lock wait) | 10.21 (not measured) | 9.71 (6.10) | 10.71 (not measured) | 20.01 (14.70) |

Without the compositor wait, which the baseline did not count, the CPU path's work per frame is:
- Albums: about 37 ms, down 41 %.
- Tracks: about 21 ms, down 57 %.

During Tracks the app is compositor-bound. About 15 ms of each frame waits for SurfaceFlinger,
which composites the 2.6-megapixel layer on SwiftShader.

## Idle

| Scenario | Baseline | Now |
|---|---|---|
| Static screen, nothing playing | 0 frames in 20 s | 0 frames in 20 s |
| Home while playing (mini bar only) | 4.0 fps, ~28 ms each | 1–2 fps (on each new second of the position), ~20 ms each |

## App switching and exit

| Scenario | Baseline | Now |
|---|---|---|
| Home → reopen, resume to first frame presented (3 runs) | 117, 71, 75 ms | see below |
| App switch → back (3 runs) | 72, 71, 59 ms | see below |
| Background frame (once a second, no window) | ≤ 15–20 ms, typically 1 ms | unchanged |
| Playback in the background (Home, switch, Back) | keeps playing | keeps playing |
| Swipe-away from Recents while playing | **hang**: "Destroy timeout of remove-task", the process stays playing with a dead UI, relaunch shows the splash screen forever | quits: `on_exit` 0.5 ms, onDestroy released after 158 ms, process gone, relaunch draws its first frame after 270 ms |
| Cold start, first frame presented | 320–390 ms | ~270 ms |
| ANR / "Input dispatching timed out" | none | none |

## What was changed, and why

1. **Profiling on Android.** Added the `plexdio_profile` launch extra and the lifecycle timings,
   so every step below was measured instead of guessed.
2. **Build profile.** The release profile is `opt-level = "z"` (size) to keep the APK and the
   desktop downloads small. The crates that run every frame are now built at `opt-level = 3`:
   - egui, epaint, emath, ecolor, egui-winit
   - the software rasteriser (hdrshot-egui-backend)
   - softbuffer
   - image, zune-jpeg, png, fdeflate (artwork)
   - skrifa, vello_cpu, harfrust (glyphs)
   - plexdio itself

   Effect: −11 % on Albums, −22 % on Tracks.

   | Size | Before | After |
   |---|---|---|
   | APK | 68.5 MB | 71.5 MB |
   | arm64 `.so` | 23.2 MB | 25.0 MB |
   | x86_64 `.so` | 27.3 MB | 28.3 MB |

   Desktop builds get the same overrides. The Linux binary size before and after is in the
   size table at the end.
3. **Window surface (Android only).** On Android softbuffer allocated a new, zeroed 10 MB buffer
   for every frame, so page faults showed up as "fill", and it swizzled every pixel BGRA→RGBA on
   present. `ui/surface.rs` now:
   - keeps one RGBX frame, with textures swizzled at upload by the renderer;
   - sets the window's buffer geometry only when the size changes (it was set on every frame);
   - copies rows into the locked window buffer with `memcpy`.

   Fill went from 10–11 ms to 1.6–1.8 ms. Desktop still uses softbuffer, but also calls
   `resize` only on a real size change.
4. **Primitive cache off on Android.** The rasteriser's cache re-rasterises each moved primitive
   into its own freshly allocated buffer, then composites it twice. While scrolling everything
   moves: simpleperf showed 10–15 % of the time in kernel page faults from those allocations.
   Drawing straight into the frame cut Albums from 50.7 to 42.7 ms and its slowest frame from
   94 to 59 ms. Desktop keeps the cache.
5. **Repaints.**
   - A playback error asked for a repaint on every frame, a busy loop for as long as the error
     was shown. It now asks once a second.
   - The visualiser asked for 30 fps on any main screen while playing, but the touch layout
     never draws it. It no longer does that in the touch layout.
   - The touch mini bar repainted 4× a second while playing. It now repaints as the playback
     position reaches the next second.

   Every other `request_repaint_after` was checked. Each runs only while something visibly
   moves: download progress, long-press, the Now playing visualiser, the desktop seek bar, timed
   lyrics, or a job being polled.
6. **Texture uploads.** Decoded artwork arrived in bursts after a fling and was all uploaded in
   one frame. Now at most 4 images are uploaded per frame, and the rest go on the next frames.
   Decoding was already off the UI thread (`cache::images::ImageService`). Long lists were
   already virtualised: `show_rows`, and in the touch layout only the visible rows are laid out.
7. **Swipe-away / destroy.** NativeActivity's `onDestroy` waits until `android_main` returns, and
   winit 0.30 ignores the destroy ("TODO: forward onDestroy notification"). The result was a
   Java main thread blocked in `onDestroy` for good. Now:
   - `MainActivity.onDestroy` tells the native side first (`NativeBridge.onDestroying`).
   - The runner leaves its event loop and `on_exit` runs; it is bounded, with no joins.
   - A watchdog ends the process if that takes over 2 s.
   - The process then ends, because winit cannot start a second event loop in the same process.
     The next launch is a clean cold start that restores the queue, paused.

   The session (queue and position) is now also saved at suspend, because Android may kill a
   backgrounded process without any callback. **Behaviour change:** swiping Plexdio away from
   Recents stops playback and quits. Home and Back keep playing.

   System font-size, locale and similar configuration changes were not in the manifest's
   `configChanges`, so they recreated the activity and hit the same hang. They are now handled
   without recreating it. The app has its own text size setting and ignores those changes.
