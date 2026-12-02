# Android performance

How to profile Plexdio on Android, the measurements behind the Android performance work (unreleased), and
what was changed and why.

> **Renderer status.**
> - **OpenGL ES is the default on Android, but it is unmeasured on real hardware.** Every number
>   here comes from an emulator whose GPU is SwiftShader, which runs on the host CPU. There, GL
>   was no faster than the CPU path.
> - **The CPU fallback is automatic.** If EGL/GL cannot start, cannot make a surface on resume,
>   or keeps failing mid-run, the app switches to the CPU rasteriser by itself and logs it.
> - **`--ez plexdio_cpu true` forces the CPU path.**
> - Compare both on a real phone with the recipe under "Why GL is not faster here" before
>   relying on GL.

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

No hardware-GPU emulator mode was available. The emulator runs in a separate `android` container,
controlled through an HTTP API that only takes a device name (no `-gpu host`/`angle_indirect`
option). The worker has no `/dev/dri`, no `nvidia-smi` and no `/dev/kvm`, and the guest reports
"ANGLE (Vulkan SwiftShader)". So every GL number below is GL on a CPU renderer.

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
| **Final, CPU fallback** (`--ez plexdio_cpu true`) | 43.6 | 70 | 76 | 22.9 | 36.5 | 55 | 20 | 27.3 |
| **Final, OpenGL ES (default)** | 48.0 | 79 | 177 | 20.8 | 44.9 | 70 | 177 | 22.2 |
| Re-run after the resume/artwork review, CPU (no code change on this path) | 47.6 | 78 | 147 | 21.0 | 35.9 | 79 | 14 | 27.8 |
| Re-run after the resume/artwork review, GL | 46.6 | 68 | 96 | 21.4 | 45.3 | 61 | 66 | 22.0 |

Run-to-run noise on this emulator is about ±4 ms per frame. The CPU Albums figure has measured
42.7, 43.6 and 47.6 ms with the same code.

Notes on the last two rows:
- The final CPU run overlapped a Linux release build on the same host, so it is a little noisier
  than the row above it. The code is the same.
- The GL row was measured twice, with the same result (47.7 / 45.9 ms an hour earlier).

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

Final stage averages, scroll windows only:

| Path | List | ui | tessellate | fill | render | present (lock wait) |
|---|---|---|---|---|---|---|
| CPU fallback | Albums | 0.61 | 0.14 | 1.68 | 30.50 | 11.23 (7.06) |
| CPU fallback | Tracks | 0.53 | 0.15 | 1.81 | 13.23 | 20.81 (15.22) |
| OpenGL ES | Albums | 0.65 | 0.14 | — | 28.71 | 18.55 |
| OpenGL ES | Tracks | 0.56 | 0.16 | — | 27.21 | 17.07 |

On GL, "render" is the time spent issuing egui_glow's draw calls and "present" is
`eglSwapBuffers`. The present includes vsync and the wait for the GPU.

### Why GL is not faster here, and why it is still the default

> **The emulator cannot prove that GL is faster on real hardware.** On this emulator the GL
> path measured *worse* than the CPU path:
> - scrolling: 48.0 / 44.9 ms per frame against 43.6 / 36.5 ms;
> - 177 frames over 50 ms in each list;
> - resume to first frame: up to 293 ms in the final run, 329 ms in an earlier one and 361 ms in
>   the last smoke run (73–361 ms across all GL resumes).
>
> GL is the default only because a real GPU should do this work in a fraction of the time. That
> is an expectation, not a measurement. **`--ez plexdio_cpu true` forces the CPU path. The
> operator should compare both paths on the phone** with the recipe below before relying on GL.

The emulator's GL is ANGLE on SwiftShader on the host. Every GL call is serialised over the
emulator's `goldfish_pipe` to a CPU renderer. Issuing about 25 draw batches and their vertex
uploads therefore costs about 27 ms whatever is on screen, which is why the GL path takes as long
for Tracks as for Albums.

On a real GPU the same draw calls take a millisecond or two. The CPU rasteriser has to fill
2.6 megapixels a frame on a single core, which no phone CPU does at 60 fps. GL is therefore the
default on Android, and the tuned CPU rasteriser is the automatic fallback.

A phone without working GLES is never left with a broken app. The fallback needs no launch extra.
In `crates/plexdio/src/ui/runner.rs`:

| Failure | Where | What happens |
|---|---|---|
| EGL/GL fails at start-up (display, config, context, surface, glow or painter) | `Gl::new` returns an error (`gl.rs`); `new_renderer` catches it at `runner.rs:530–532` | The app logs "OpenGL ES unavailable (…); drawing on the CPU" and starts on the CPU path. |
| The EGL surface cannot be made on resume | `runner.rs:505–512` | The app logs "OpenGL ES surface failed on resume (…); drawing on the CPU" and switches to a CPU renderer. `textures_lost` (`runner.rs:578`) re-queues the full font atlas, and the app drops its artwork textures (`UiApp::on_textures_lost`, `app.rs:4602`) so they upload again. |
| GL frames keep failing mid-run (e.g. a lost context) | counted at `runner.rs:754`; after 3 in a row, `runner.rs:601` calls `replace_gl_with_cpu` (`runner.rs:555`) | Same switch to the CPU path, on the next frame. |

The resume path was checked on the emulator with the test-only extra
`--ez plexdio_test_gl_resume_fail true`. The app started on GL, went Home and came back on the
CPU path within 164 ms, with text and artwork intact:
![](perf/fallback-cpu-after-gl-resume-failure.png)

**GL has not been measured on real hardware.** Only the emulator was available for this work. To
A/B it on a phone, use the same APK:

```sh
adb install -r Plexdio-<ver>-android.apk
# sign in once against your server (or mockplex with --es plex_tv_url http://HOST:PORT)
ANDROID_SERIAL=<serial> PLEX_URL=http://HOST:PORT tools/android-perf.sh out-gl albums tracks idleplay home switch
ANDROID_SERIAL=<serial> PLEX_URL=http://HOST:PORT EXTRA_ARGS="--ez plexdio_cpu true" tools/android-perf.sh out-cpu albums tracks idleplay home switch
grep SUMMARY out-gl/summary.txt out-cpu/summary.txt
```

The tap coordinates in the script are for a 1080×2400 portrait screen. `LIB_TAB`, `ALBUMS_CHIP`,
`TRACKS_CHIP`, `FIRST_TRACK` and `HOME_TAB` override them for other screens.

### Against the acceptance targets (emulator)

| Target | Result |
|---|---|
| Per-frame total during scrolling cut by ≥ 50 % | **Not met as measured.** Wall-clock totals on the CPU path are −30 % (Albums) and −25 % (Tracks). Counting only the app's own work (the baseline did not count the compositor wait): −41 % (Albums) and −57 % (Tracks). |
| No frame over 50 ms | **Not met.** Worst frame went from 143 to 59–70 ms (Albums) and from 88 to 53–55 ms (Tracks). Frames over 50 ms went from 153 to 43–76 (Albums) and from 115 to 7–20 (Tracks). |
| ≥ 30 fps while scrolling | **Not met** on this emulator: 23 fps (Albums), 27–28 fps (Tracks), up from 14.6 / 18.3. Tracks is capped by the SwiftShader compositor at about 28–30 fps, whatever the app does. |
| Idle ≈ 0 fps | Met: 0 frames in 20 s. While music plays, the mini bar draws once a second. |
| Resume → first frame < 300 ms | Met on the CPU path: 62–114 ms. **Not reliably met on GL** on this emulator: 45–361 ms over 38 GL resumes. 3 were over 300 ms (329, 348 and 361 ms). The final run's 10 were all under it (76–293 ms; see "GL resume breakdown"). The time goes into SwiftShader's first draw into the new EGL surface. |
| No ANR / input dispatching time-outs | Met in every run. |
| Audio keeps playing through Home / switch / Back | Met. The media session stays PLAYING and the position advances. |
| Exit: `on_exit` within 1 s, no ANR | Met: `on_exit` takes 0.5–1.3 ms, and onDestroy is released after 6–158 ms. |

The emulator is not representative of a phone for the first three rows: its GPU and its
compositor run on the host CPU. The real-device recipe above measures the same thing on a phone.

## GL resume breakdown

The `resume to first frame` line now breaks the time down:
- window + EGL surface creation;
- the wait for the first frame;
- the first frame's ui, tessellate, render and present/swap.

Code check:
- `suspended()` calls only `Gl::detach`, which makes the context not-current and drops the EGL
  surface.
- The EGLDisplay, EGLContext, glow context and egui_glow Painter, with its font atlas and
  textures, stay inside the saved `Renderer::Gl`.
- `resumed()` calls only `Gl::attach`: `eglCreateWindowSurface`, make-current and the swap
  interval.
- `Gl::new` runs only when there is no saved renderer. The atlas is re-sent only after a GL
  failure.

So nothing is rebuilt needlessly.

The texture uploads still pending at the first frame after resume are small: 44–96k px in total.
The cost is the **first draw into the new surface**: the emulator's ANGLE on Vulkan SwiftShader
builds its swapchain on the host CPU. Pre-creating or pre-warming the surface would only move that
time into "surface create", which is still counted from `resumed()`, so no fix was made. On a real
GPU this step should take a few milliseconds, but that has not been measured.

All 10 Home → reopen and 10 app-switch → back runs of the final code (GL). "First render" is the
first draw into the new surface.

| Run | Total (ms) | Surface create | Wait | First ui | First render | Swap |
|---|---|---|---|---|---|---|
| Home 1 | 173.6 | 17.7 | 0.3 | 2.8 | 126.4 | 26.1 |
| Home 2 | 226.3 | 21.2 | 0.7 | 1.2 | 170.0 | 32.9 |
| Home 3 | 112.2 | 17.7 | 1.5 | 1.0 | 50.0 | 41.8 |
| Home 4 | 75.7 | 17.4 | 0.2 | 1.3 | 31.4 | 25.2 |
| Home 5 | 131.5 | 17.5 | 0.2 | 0.9 | 86.7 | 26.1 |
| Switch 1 | 256.2 | 16.2 | 0.6 | 2.2 | 157.5 | 79.5 |
| Switch 2 | 292.9 | 29.4 | 0.8 | 1.2 | 199.2 | 62.0 |
| Switch 3 | 238.2 | 23.1 | 0.3 | 0.8 | 203.5 | 10.4 |
| Switch 4 | 201.3 | 17.2 | 0.9 | 1.2 | 132.2 | 49.2 |
| Switch 5 | 238.6 | 35.1 | 0.2 | 0.8 | 188.3 | 14.0 |

An earlier run of the same instrumentation build gave totals of:
- Home: 151, 128, 163, 156 and 209 ms;
- Switch: 270, 248, 275, 348 and 274 ms.

Its first render took 92–257 ms. The media session stayed PLAYING in every background check.

## Idle

| Scenario | Baseline | Now |
|---|---|---|
| Static screen, nothing playing | 0 frames in 20 s | 0 frames in 20 s |
| Home while playing (mini bar only) | 4.0 fps, ~28 ms each | 1–2 fps, on each new second of the position. GL: ~31 ms per frame. CPU without the primitive cache: ~45 ms per frame, because the whole Home page is re-rasterised each frame. |

## App switching and exit

| Scenario | Baseline | Now |
|---|---|---|
| Home → reopen, resume to first frame presented (3 runs) | 117, 71, 75 ms | CPU 114, 97, 70 ms; GL 293, 219, 229 ms |
| App switch → back (3 runs) | 72, 71, 59 ms | CPU 74, 62, 75 ms; GL 182, 145, 45 ms |
| Main thread in onPause / onStop / onResume | not measured | 0–1 ms |
| Main thread in surfaceDestroyed (native releases the window) | not measured | CPU 1–5 ms; GL 4–166 ms (EGL surface release) |
| Background frame (once a second, no window) | ≤ 15–20 ms, typically 1 ms | unchanged |
| Playback in the background (Home, switch, Back) | keeps playing | keeps playing |
| Swipe-away from Recents while playing | **hang**: "Destroy timeout of remove-task", the process stays playing with a dead UI, relaunch shows the splash screen forever | quits: `on_exit` 0.5 ms, onDestroy released after 158 ms, process gone, relaunch draws its first frame after 270 ms |
| Cold start, first frame presented | 320–390 ms | CPU ~270 ms; GL 460–535 ms (about 430 ms of it is setting up EGL on SwiftShader) |
| ANR / "Input dispatching timed out" | none | none |

"Destroy timeout of remove-task" still appears in logcat on a swipe-away. Android logs it when
the activity is not destroyed within 1 s of the task removal. The Java timings show that our main
thread is idle during that second: onPause returned after 0 ms, and the system only starts stopping
the activity once its close transition is over. The process then exits cleanly. The baseline logged
the same line, and there the main thread then hung in onDestroy for good.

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

   Desktop builds get the same overrides.

   | Linux | Before | After |
   |---|---|---|
   | Binary | 29.2 MB | 31.4 MB |
   | Tarball | 15.8 MB | 17.1 MB |

   The final APK, with the GL backend added, is 71.7 MB.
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
8. **OpenGL ES on Android** (`ui/gl.rs`). egui_glow draws on an EGL window surface. The EGL
   context and the painter (fonts and artwork textures) live for the app's lifetime; only the
   window surface is released on suspend and re-created on resume.
   - If EGL or the painter fails, the app logs it and uses the CPU path.
   - `--ez plexdio_cpu true` forces the CPU path.
   - The Now playing visualiser becomes a texture drawn under egui's shapes.
   - Desktop rendering is unchanged.

### Where the CPU Albums scroll frame goes

Taken from the existing profiler logs of the final CPU runs: `perf-final-cpu` and the re-run, 8
scroll windows each. The profiler logs 2 s window averages plus each window's slowest frame, not
per-frame times. "p95" is therefore the 95th percentile of the window averages, not of single
frames.

| Stage (ms) | Final CPU: avg | p95 (windows) | share | Re-run CPU: avg | p95 (windows) | share |
|---|---|---|---|---|---|---|
| ui | 0.61 | 0.95 | 1.4 % | 0.59 | 0.80 | 1.2 % |
| tessellate | 0.14 | 0.15 | 0.3 % | 0.13 | 0.16 | 0.3 % |
| fill | 1.68 | 2.01 | 3.8 % | 1.71 | 2.05 | 3.6 % |
| **render (rasterise)** | **30.50** | **36.99** | **69.1 %** | **35.38** | **42.94** | **73.5 %** |
| present | 11.23 | 13.35 | 25.4 % | 10.31 | 11.28 | 21.4 % |
| – of which waiting for a compositor buffer | 7.06 | 9.41 | 16.0 % | 6.26 | 7.36 | 13.0 % |
| total | 44.16 | 51.36 | | 48.13 | 55.41 | |
| slowest frame per window | 58.96 | 69.70 | | 60.84 | 78.10 | |

Rasterising is about 70 % of the frame, so one experiment was tried on it (next section,
"opt-level 3 for the LTO link"). It did not clear the noise.

## Tried and dropped

All measured on the same emulator:

| Change | Result |
|---|---|
| Drawing artwork as a plain textured quad instead of a rounded rectangle | 43.3 vs 42.7 ms: no gain. Corner tessellation is not the cost. |
| Damage-only present (copy only changed rows; `ANativeWindow_lock` with a dirty rectangle) | Worse: lock wait 18–33 ms. Android copies the unchanged area back from the previous buffer inside the lock, which costs more than the copy it saves. |
| Skipping the frame clear when egui's first shape covers the screen | No effect. The app's first shape is not a full-screen rectangle, so the 1.7 ms clear stays. |
| Reduced render resolution (compositor upscaling) | Not done. Text and art would be softer, which is a product decision. It could be offered as an opt-in setting. |
| opt-level 3 for the LTO link (`plexdio-android`) and `strength_reduce`. With fat LTO the whole program is re-optimised at the final crate's opt-level, which is still "z". | CPU Albums: 40.6 and 41.9 ms, against 42.7, 43.6 and 47.6 ms without it. That is −3.4 ms on average, inside the ±4 ms noise, so it was reverted. Tracks: 35.5 / 34.9 against 35.3–36.5 ms. GL: 47.2 / 44.8 ms, unchanged. Frames over 50 ms in Albums did fall (11 and 34, against 43–147), so this may be worth retrying with a longer run. The x86_64 `.so` grew from 28.4 to 29.2 MB. |
| Smaller artwork textures for the CPU album grid | Not applicable, so no change. Artwork is already decoded and resized off the UI thread to its size bucket (`cache/images.rs` `decode`: 64/200/400 px). On a 411 dp phone the grid's art is drawn at about 164 dp ≈ 431 px from a 400 px texture (slightly magnified), and track thumbnails at about 115 px from a 200 px texture (within 2×). The rasteriser's cost follows the pixels it fills, not the texture size. Both lists are virtualised (`show_rows`; a constant 22–24 primitives per frame while scrolling). |

## Screenshots

Same emulator, 1080×2400, scaled to half size:

| Before: Tracks | After: Tracks (GL) | Before: Albums | After: Albums (GL) |
|---|---|---|---|
| ![](perf/before-tracks.png) | ![](perf/after-tracks.png) | ![](perf/before-albums.png) | ![](perf/after-albums.png) |

| Right after resume (GL, app switch) | Right after resume (CPU, Home) | Relaunch after swipe-away |
|---|---|---|
| ![](perf/after-resumed-gl.png) | ![](perf/after-resumed-cpu.png) | ![](perf/after-swipe-relaunch.png) |

Each was taken within 3 s of the event. They show the current content, with the playing track
highlighted, and no black or stale frame. Raw summaries are in `docs/perf/*-summary.txt`.
