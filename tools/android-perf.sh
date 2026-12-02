#!/usr/bin/env bash
# Scripted Android performance run (docs/android-perf.md).
#
#   tools/android-perf.sh OUTDIR [scenario...]
#
# Needs: the APK installed on the device, mockplex reachable from it (PLEX_URL, e.g.
# http://10.250.136.3:32501 for `mockplex --bind 0.0.0.0 --port 32501 --synthetic 3000`), and a
# signed-in session (the first launch against mockplex signs in on its own).
# Scenarios (default: all): albums tracks idle idleplay home switch back swipe
# Environment: ANDROID_SERIAL (device), PLEX_URL, EXTRA_ARGS (extra `am start` flags, e.g.
# "--ez plexdio_cpu true"), RESUME_RUNS (home/switch repetitions, default 3).
# Each writes OUTDIR/<scenario>.log (logcat: Plexdio, ActivityManager, Choreographer) and the
# summary lines go to OUTDIR/summary.txt.
#
# Taps are for a 1080x2400 screen at 420 dpi (the default emulator); set the coordinates below
# for other screens.
set -euo pipefail

OUT=${1:?usage: android-perf.sh OUTDIR [scenario...]}
shift || true
SCENARIOS=${*:-albums tracks idle idleplay home switch back swipe}
DEV=${ANDROID_SERIAL:-emulator-5554}
PLEX_URL=${PLEX_URL:-http://10.250.136.3:32501}
PKG=com.kruxsys.plexdio
ACT=$PKG/.MainActivity
A=(adb -s "$DEV")
mkdir -p "$OUT"

# Touch layout: bottom navigation's Library tab, the Albums/Tracks chips, the list area to swipe in.
LIB_TAB=${LIB_TAB:-"540 2250"}
ALBUMS_CHIP=${ALBUMS_CHIP:-"360 567"}
TRACKS_CHIP=${TRACKS_CHIP:-"585 567"}
FIRST_TRACK=${FIRST_TRACK:-"350 1255"}
HOME_TAB=${HOME_TAB:-"108 2250"}
SWIPE_X=540; SWIPE_TOP=700; SWIPE_BOTTOM=1900

log() { echo "$*" | tee -a "$OUT/summary.txt"; }

start_app() { # cold start with profiling
  "${A[@]}" shell am force-stop $PKG
  "${A[@]}" logcat -c
  "${A[@]}" shell am start -n $ACT --es plex_tv_url "$PLEX_URL" --ez plexdio_profile true ${EXTRA_ARGS:-} >/dev/null
  sleep "${1:-6}"
}

capture() { # scenario name: dump the filtered logcat since the last clear
  "${A[@]}" logcat -d -v time -s Plexdio:I ActivityManager:W ActivityTaskManager:I Choreographer:I InputDispatcher:W >"$OUT/$1.log" || true
  local anr
  anr=$(grep -cE "ANR in $PKG|Input dispatching timed out" "$OUT/$1.log" || true)
  local skipped
  skipped=$(grep -c "Skipped [0-9]* frames" "$OUT/$1.log" || true)
  log "[$1] ANR/input timeouts: $anr; Choreographer 'Skipped frames' lines: $skipped"
}

tap() { "${A[@]}" shell input tap $1; }

media_state() { # the app's session: state and position
  "${A[@]}" shell dumpsys media_session | grep -m1 -oE "state=PLAYING\([0-9]\), position=[0-9]+|state=PAUSED\([0-9]\), position=[0-9]+" || echo "not playing"
}

scroll() { # name, chip: 30 flings down and 15 up through the list
  local name=$1 chip=$2
  start_app 8
  tap "$LIB_TAB"; sleep 2
  tap "$chip"; sleep 3
  "${A[@]}" logcat -c
  sleep 2.2 # let a profile window close with nothing in it
  for _ in $(seq 1 30); do
    "${A[@]}" shell input swipe $SWIPE_X $SWIPE_BOTTOM $SWIPE_X $SWIPE_TOP 250
  done
  for _ in $(seq 1 15); do
    "${A[@]}" shell input swipe $SWIPE_X $SWIPE_TOP $SWIPE_X $SWIPE_BOTTOM 250
  done
  sleep 3
  "${A[@]}" exec-out screencap -p >"$OUT/$name.png"
  capture "$name"
  grep "frame profile:" "$OUT/$name.log" | sed 's/.*frame profile/frame profile/' | tee -a "$OUT/summary.txt" || true
  python3 - "$OUT/$name.log" <<'PY' | tee -a "$OUT/summary.txt"
import re, sys
rows = [l for l in open(sys.argv[1], errors="replace") if "frame profile:" in l and "with video" not in l]
fr = tot = mx = slow = 0.0
for l in rows:
    m = re.search(r"([\d.]+) fps; per frame total ([\d.]+) ms \(max ([\d.]+), (\d+) over", l)
    if not m:
        continue
    fps, t, x, s = map(float, m.groups())
    n = fps * 2.0  # frames in a 2 s window (approximately)
    fr += n; tot += t * n; mx = max(mx, x); slow += s
busy = [float(re.search(r"([\d.]+) fps", l).group(1)) for l in rows]
busy = [b for b in busy if b >= 5]
if fr:
    print(f"  SUMMARY {sys.argv[1].rsplit('/',1)[-1]}: mean total {tot/fr:.1f} ms/frame, max {mx:.1f} ms, frames > 50 ms: {int(slow)}, fps while scrolling (windows >= 5 fps): {sum(busy)/max(len(busy),1):.1f}")
PY
}

albums() { scroll albums "$ALBUMS_CHIP"; }
tracks() { scroll tracks "$TRACKS_CHIP"; }

idle() { # static screen (nothing playing) for 20 s
  start_app 8
  "${A[@]}" shell input keyevent KEYCODE_MEDIA_PAUSE
  sleep 4
  "${A[@]}" logcat -c
  sleep 20
  capture idle
  local n
  n=$(grep -c "frame profile:" "$OUT/idle.log" || true)
  log "[idle] profile lines in 20 s (one per 2 s window with any frame): $n"
  grep "frame profile:" "$OUT/idle.log" | tee -a "$OUT/summary.txt" || true
}

play() { # play the first track of Library > Tracks and confirm the media session
  tap "$LIB_TAB"; sleep 2
  tap "$TRACKS_CHIP"; sleep 2
  tap "$FIRST_TRACK"; sleep 4
  log "  playback: $(media_state)"
}

resume_cycle() { # name, how to leave
  local name=$1 leave=$2
  start_app 8
  play
  "${A[@]}" logcat -c
  for i in $(seq 1 "${RESUME_RUNS:-3}"); do
    case $leave in
      home) "${A[@]}" shell input keyevent KEYCODE_HOME ;;
      switch) "${A[@]}" shell am start -a android.settings.SETTINGS >/dev/null ;;
    esac
    sleep 4
    log "  [$name $i] in background: $(media_state)"
    "${A[@]}" shell am start -n $ACT >/dev/null
    sleep 3
    [ "$i" = "${RESUME_RUNS:-3}" ] && "${A[@]}" exec-out screencap -p >"$OUT/$name-resumed.png"
  done
  capture "$name"
  grep -E "lifecycle:" "$OUT/$name.log" | grep -v "background frame" | tee -a "$OUT/summary.txt" || true
  grep "lifecycle: background frame" "$OUT/$name.log" | awk '{print $(NF-1)}' | sort -n | tail -1 | sed 's/^/  slowest background frame ms: /' | tee -a "$OUT/summary.txt" || true
  log "  after: $(media_state)"
}

home() { resume_cycle home home; }
switch() { resume_cycle switch switch; }

idleplay() { # static screen while playing for 20 s: only the seek bar / clock should repaint
  start_app 8
  play
  tap "$HOME_TAB"; sleep 4
  "${A[@]}" logcat -c
  sleep 20
  capture idleplay
  grep "frame profile:" "$OUT/idleplay.log" | sed 's/.*frame profile/frame profile/' | tee -a "$OUT/summary.txt" || true
}

back() { # Back at the root moves the task to the back (playback continues)
  start_app 8
  play
  "${A[@]}" logcat -c
  "${A[@]}" shell input keyevent KEYCODE_BACK
  sleep 1
  "${A[@]}" shell input keyevent KEYCODE_BACK
  sleep 4
  log "  [back] in background: $(media_state)"
  capture back
  grep -E "lifecycle:|exiting" "$OUT/back.log" | tee -a "$OUT/summary.txt" || true
}

swipe() { # swipe away from Recents while playing: `am stack remove` of the task does the same
  start_app 8
  play
  "${A[@]}" logcat -c
  local task
  task=$("${A[@]}" shell am stack list | grep -m1 -oE "taskId=[0-9]+: $PKG" | grep -oE "[0-9]+")
  "${A[@]}" shell am stack remove "$task"
  sleep 6
  capture swipe
  grep -E "lifecycle:|exiting|Destroy timeout|MainActivity:" "$OUT/swipe.log" | tee -a "$OUT/summary.txt" || true
  log "  [swipe] process: $("${A[@]}" shell pidof $PKG || echo gone); session: $(media_state)"
  "${A[@]}" logcat -c
  "${A[@]}" shell am start -n $ACT --es plex_tv_url "$PLEX_URL" --ez plexdio_profile true >/dev/null
  sleep 6
  "${A[@]}" exec-out screencap -p >"$OUT/swipe-relaunch.png"
  log "  [swipe] relaunch: $(grep -m1 -oE "resume to first frame presented [0-9.]+ ms" <("${A[@]}" logcat -d -s Plexdio:I) || echo "NO FRAME (hang)")"
}

log "== $(date -Is) device $DEV, scenarios: $SCENARIOS"
for s in $SCENARIOS; do
  log "== $s"
  $s
done
