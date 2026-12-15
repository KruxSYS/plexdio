#!/usr/bin/env bash
# YouTube Music sign-in soak (0.4.2): mockplex with a 120 s PSIDTS lifetime, Plexdio (debug, Linux) refreshing every 30 s,
# on a private Xvfb :77, for SOAK_SECS (default 1320 = 11 lifetimes). Needs Xvfb, xdotool, ImageMagick and a debug build (cargo build --workspace). Logs and screenshots go to $SOAK_DIR.
set -u
S=$(cd "$(dirname "$0")/../.." && pwd); W=${SOAK_DIR:-/tmp/plexdio-soak}
PORT=32510; SECS=${SOAK_SECS:-1320}
cd $S
pgrep -f '^Xvfb :77' >/dev/null || { Xvfb :77 -screen 0 1400x1000x24 >/dev/null 2>&1 & sleep 1; }
pkill -f "mockplex --port $PORT" ; sleep 0.5
rm -rf $W; mkdir -p $W/home/config
echo '{"ytm_enabled": true}' > $W/home/config/config.json
# The mock's cookie, straight from its source (never echoed).
python3 -I -c "import re,sys; s=open(sys.argv[1]).read(); print(re.search(r'pub const COOKIE: &str = \"([^\"]+)\"', s).group(1), end='')" crates/mockplex/src/ytm.rs > $W/home/config/plexdio-ytm.secret
chmod 600 $W/home/config/plexdio-ytm.secret
./target/debug/mockplex --port $PORT --ytm-psidts-ttl 120 > $W/mock.log 2>&1 &
MOCK=$!
sleep 1
DISPLAY=:77 PLEXDIO_HOME=$W/home PLEXDIO_YTM_REFRESH_SECS=30 PLEXDIO_YTM_URL=http://127.0.0.1:$PORT \
  ./target/debug/plexdio --plex-tv-url http://127.0.0.1:$PORT --no-browser > $W/stderr.log 2>&1 &
APP=$!
sleep 5
WIN=$(DISPLAY=:77 xdotool search --pid $APP | head -1)
DISPLAY=:77 xdotool windowsize $WIN 1280 900 windowmove $WIN 0 0
sleep 2
# Sign in to the mock Plex (auto-approved) and open the Music library.
DISPLAY=:77 xdotool mousemove 640 540 click 1; sleep 7
DISPLAY=:77 xdotool mousemove 690 165 click 1; sleep 6
DISPLAY=:77 import -window root $W/start.png
echo "soak started $(date -u +%FT%TZ) for ${SECS}s app=$APP mock=$MOCK win=$WIN" > $W/state
sleep $SECS
DISPLAY=:77 import -window root $W/end-home.png
echo "soak finished $(date -u +%FT%TZ)" >> $W/state
