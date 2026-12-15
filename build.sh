#!/usr/bin/env bash
# Builds, tests and releases Plexdio. The version comes from one place: [workspace.package] version in Cargo.toml.
#
#   ./build.sh                 release exe -> dist/plexdio.exe (no installer, nothing published)
#   ./build.sh test            run the test suite (host)
#   ./build.sh linux           Linux x86_64 release -> dist/Plexdio-<ver>-linux-x64.tar.gz (+ .sha256)
#   ./build.sh android         signed APK (arm64-v8a + x86_64) -> dist/Plexdio-<ver>-android.apk (+ .sha256);
#                              without the release key: dist/Plexdio-<ver>-android-debug.apk (debug key, never published)
#   ./build.sh all             dist + linux + android
#   ./build.sh release [opts]  build and stage a release, then publish it (see below)
#   ./build.sh publish [opts]  publish an already staged release into the website's releases volume
#
# release: refuses a version that is already staged; needs a "## [x.y.z] - YYYY-MM-DD" section in CHANGELOG.md.
#   1. cross-builds the release exe and checks its imports (system DLLs only, tools/allowed-imports.txt)
#   2. Plexdio-<ver>-win-x64-portable.zip  (Plexdio/plexdio.exe + portable marker + README.txt + LICENSE.txt)
#   3. Plexdio-<ver>-win-x64-setup.exe     (installer/plexdio.iss, Inno Setup 7 under Wine: $ISCC)
#   4. Plexdio-<ver>-linux-x64.tar.gz      (as `linux`)
#   5. Plexdio-<ver>-android.apk           (as `android`, signed with the release key: required, see below)
#   6. SHA-256, sizes, NOTES.md and the update manifests in releases/ (a mirror of the volume; git-ignored)
#   7. copies the four packages and SHA256SUMS to dist/
#   8. publishes into the volume (as `publish`), unless --no-publish
#   options: --channel stable|beta (stable)  --released YYYY-MM-DD (the CHANGELOG date)
#            --volume NAME  --no-publish  --releases-dir DIR (releases/)  --no-android (Windows + Linux only)
#            --no-linux (no tarball; with --no-android a Windows-only release: the Linux and Android
#            manifests keep pointing at the last version that had those packages)
#
# publish: copies releases/ into a Docker volume through a throwaway alpine container without network (the files
#   travel as a tar stream, so a remote Docker daemon works too). Binaries first, then api/releases.json, then the
#   update manifests, each via a temporary file and mv. Refuses a version the volume already has.
#   options: --volume NAME (live-plexmusicplayer_plexdio-releases)  --version X.Y.Z (Cargo.toml)  --releases-dir DIR
#   Volumes: live-plexmusicplayer_plexdio-releases (live site), stage-plexmusicplayer_plexdio-releases (staging),
#            dev-plexmusicplayer_plexdio-releases (a local `docker compose up`).
#
# linux: cargo-zigbuild against glibc $LINUX_GLIBC (so the binary runs on older distros than the build host),
#   then a tarball Plexdio-<ver>-linux-x64/ with plexdio, plexdio.desktop, plexdio.png, README.txt,
#   LICENSE.txt and install.sh (per-user install into ~/.local). Needs zig + cargo-zigbuild and libasound2-dev.
# android: see tools/setup-android.sh for the SDK/NDK/cargo-ndk it needs. The release key's settings
#   (PLEXDIO_KEYSTORE, PLEXDIO_KEYSTORE_PASS, PLEXDIO_KEY_ALIAS, PLEXDIO_KEY_PASS) come from $PLEXDIO_SIGNING_ENV
#   (default ../secrets/android-signing.env, outside the repository) and are exported for the Gradle step only;
#   without that file, PLEXDIO_KEYSTORE etc. already in the environment are used. With neither, `android` signs
#   with the local debug key and names the APK ...-android-debug.apk; `release` refuses to build, and checks
#   that the APK is not signed by "CN=Android Debug" and has v2 and v3 signatures.
set -euo pipefail
cd "$(dirname "$0")"
TARGET=x86_64-pc-windows-gnu
LINUX_GLIBC=2.31
ALPINE="alpine:3.22@sha256:2e0b81d60597f449baa56dc25d355367869d2dca4cd57e866f1e2b52af3eb55f"
DEFAULT_VOLUME=live-plexmusicplayer_plexdio-releases
PY="python3 -I tools/release_manifest.py"
SIGNING_ENV=${PLEXDIO_SIGNING_ENV:-../secrets/android-signing.env}

build_exe() {
  cargo build --release --target "$TARGET" -p plexdio
  EXE="target/$TARGET/release/plexdio.exe"
  file "$EXE"
  ls -l "$EXE" | awk '{printf "size: %.2f MB\n", $5/1048576}'
  echo "imports:"
  local imports
  imports=$(x86_64-w64-mingw32-objdump -p "$EXE" | awk '/DLL Name/ {print $3}' | sort -fu)
  echo "$imports" | sed 's/^/  /'
  # Every import must be on the allow-list (system DLLs only; see the comments in the file).
  local bad
  bad=$(echo "$imports" | grep -v -i -x -F -f <(grep -v '^#' tools/allowed-imports.txt | sed '/^$/d') || true)
  if [ -n "$bad" ]; then
    echo "imports not on tools/allowed-imports.txt (system DLLs only):" >&2
    echo "$bad" | sed 's/^/  /' >&2
    exit 1
  fi
}

version() { $PY version Cargo.toml; }

sha256_file() { # file -> writes file.sha256 ("<hash>  <name>", sha256sum -c compatible)
  (cd "$(dirname "$1")" && sha256sum "$(basename "$1")" > "$(basename "$1").sha256")
  cat "$1.sha256"
}

build_linux() {
  local ver; ver=$(version)
  # The build host's libasound.so needs a newer glibc than the one we link against; that is between
  # libasound and the glibc of the machine that runs us (its own libasound matches it), so lld must not
  # reject it. Our own binary's symbol versions stay <= $LINUX_GLIBC (checked below).
  CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=-Wl,--allow-shlib-undefined" \
    cargo zigbuild --release --target "x86_64-unknown-linux-gnu.$LINUX_GLIBC" -p plexdio
  local bin=target/x86_64-unknown-linux-gnu/release/plexdio
  file "$bin"
  ls -l "$bin" | awk '{printf "size: %.2f MB\n", $5/1048576}'
  # The newest glibc symbol version the binary needs (the README states it).
  local glibc
  glibc=$(objdump -T "$bin" | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1 | sed 's/GLIBC_//')
  echo "needs glibc >= $glibc"
  [ "$(printf '%s\n%s\n' "$glibc" "$LINUX_GLIBC" | sort -V | tail -1)" = "$LINUX_GLIBC" ] || {
    echo "the binary needs glibc $glibc, newer than the $LINUX_GLIBC baseline" >&2; exit 1; }
  echo "shared libraries:"; objdump -p "$bin" | awk '/NEEDED/ {print "  " $2}'
  local stage; stage=$(mktemp -d "${TMPDIR:-/tmp}/plexdio-linux.XXXXXX")
  # Clears itself, so it never fires again for a caller (release has its own).
  trap 'rm -rf "$stage"; trap - RETURN' RETURN
  local dir="$stage/Plexdio-$ver-linux-x64"
  mkdir -p "$dir"
  install -m 0755 "$bin" "$dir/plexdio"
  install -m 0644 packaging/linux/plexdio.desktop "$dir/plexdio.desktop"
  install -m 0644 assets/icon.png "$dir/plexdio.png"
  install -m 0755 packaging/linux/install.sh "$dir/install.sh"
  sed -e "s/@VERSION@/$ver/g" -e "s/@GLIBC@/$glibc/g" packaging/linux/README.txt > "$dir/README.txt"
  cp LICENSE "$dir/LICENSE.txt"
  mkdir -p dist
  local tgz="dist/Plexdio-$ver-linux-x64.tar.gz"
  # Stable order, owner and times, so rebuilding the same commit gives the same tarball contents.
  tar -C "$stage" --sort=name --owner=0 --group=0 --numeric-owner --mtime="@${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}" \
    -czf "$tgz" "Plexdio-$ver-linux-x64"
  tar -tzvf "$tgz"
  sha256_file "$tgz"
}

build_android() { # [release] -> sets APK to the built file
  local mode=${1:-dev} ver; ver=$(version)
  local signed=0
  if [ -f "$SIGNING_ENV" ] || [ -n "${PLEXDIO_KEYSTORE:-}" ]; then
    signed=1
  elif [ "$mode" = release ]; then
    echo "the Android release key is missing: $SIGNING_ENV (PLEXDIO_SIGNING_ENV) or the environment must set" >&2
    echo "PLEXDIO_KEYSTORE, PLEXDIO_KEYSTORE_PASS, PLEXDIO_KEY_ALIAS and PLEXDIO_KEY_PASS; a release APK is never debug-signed" >&2
    exit 1
  else
    echo "note: no $SIGNING_ENV, signing with the local debug key (a dev build, never published)" >&2
  fi
  local sdk="${ANDROID_HOME:-}"
  [ -n "$sdk" ] && [ -d "$sdk/ndk" ] || { echo "no Android NDK under \$ANDROID_HOME ($sdk); run tools/setup-android.sh and export what it prints" >&2; exit 1; }
  command -v cargo-ndk >/dev/null || { echo "cargo-ndk is missing; run tools/setup-android.sh" >&2; exit 1; }
  rm -rf android/app/src/main/jniLibs
  # cargo-ndk builds the cdylib for both ABIs and copies libplexdio_android.so into jniLibs/<abi>/.
  # PLEXDIO_ANDROID_ABIS=x86_64 builds the emulator's ABI only (quicker test builds; never for
  # a release: `release` always builds both).
  local abis="arm64-v8a x86_64"
  [ "$mode" = release ] || abis=${PLEXDIO_ANDROID_ABIS:-$abis}
  local targets=() abi
  for abi in $abis; do targets+=(-t "$abi"); done
  cargo ndk --platform 26 "${targets[@]}" -o android/app/src/main/jniLibs build --release -p plexdio-android
  # oboe is C++ and links against the NDK's shared libc++, which must ship in the APK.
  local host_ndk; host_ndk=$(ls -d "$sdk"/ndk/*/ | sort -V | tail -1)
  local syslib="$host_ndk/toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/lib"
  for abi in $abis; do
    case $abi in
      arm64-v8a) cp "$syslib/aarch64-linux-android/libc++_shared.so" android/app/src/main/jniLibs/arm64-v8a/ ;;
      x86_64) cp "$syslib/x86_64-linux-android/libc++_shared.so" android/app/src/main/jniLibs/x86_64/ ;;
    esac
  done
  file android/app/src/main/jniLibs/*/libplexdio_android.so
  # The signing settings live only in this subshell's environment.
  (
    if [ "$signed" = 1 ]; then
      if [ -f "$SIGNING_ENV" ]; then set -a; . "$SIGNING_ENV"; set +a; fi
      [ -f "${PLEXDIO_KEYSTORE:-}" ] || { echo "PLEXDIO_KEYSTORE from $SIGNING_ENV is not a file" >&2; exit 1; }
    else
      unset PLEXDIO_KEYSTORE PLEXDIO_KEYSTORE_PASS PLEXDIO_KEY_ALIAS PLEXDIO_KEY_PASS
    fi
    cd android && ANDROID_HOME="$sdk" ANDROID_SDK_ROOT="$sdk" ./gradlew --no-daemon -q -PplexdioVersion="$ver" assembleRelease
  )
  local apk=android/app/build/outputs/apk/release/app-release.apk
  [ -f "$apk" ] || { echo "Gradle did not produce $apk" >&2; exit 1; }
  local bt; bt=$(ls -d "$sdk"/build-tools/* | sort -V | tail -1)
  local certs; certs=$("$bt/apksigner" verify -v --print-certs "$apk")
  echo "$certs" | grep -E '^Verified using v[0-9]|^Signer #1 certificate (DN|SHA-256)'
  if echo "$certs" | grep -q 'certificate DN: .*CN=Android Debug'; then
    [ "$mode" != release ] && [ "$signed" = 0 ] || { echo "the APK is signed with the Android debug key" >&2; exit 1; }
  fi
  echo "$certs" | grep -q 'Verified using v2 scheme (APK Signature Scheme v2): true' || {
    echo "the APK has no v2 signature" >&2; exit 1; }
  if [ "$signed" = 1 ]; then
    echo "$certs" | grep -q 'Verified using v3 scheme (APK Signature Scheme v3): true' || {
      echo "the APK has no v3 signature" >&2; exit 1; }
  fi
  local out="dist/Plexdio-$ver-android.apk"
  [ "$signed" = 1 ] || out="dist/Plexdio-$ver-android-debug.apk"
  mkdir -p dist
  cp "$apk" "$out"
  ls -l "$out" | awk '{printf "size: %.2f MB\n", $5/1048576}'
  sha256_file "$out"
  APK=$out
}

volume_has() { # volume version -> 0 if downloads/<version> exists in the volume
  docker run --rm --network none -v "$1:/dest:ro" "$ALPINE" test -e "/dest/downloads/$2"
}

publish() {
  local volume=$DEFAULT_VOLUME ver="" rel=releases
  while [ $# -gt 0 ]; do
    case "$1" in
      --volume) volume=$2; shift 2 ;;
      --version) ver=$2; shift 2 ;;
      --releases-dir) rel=$2; shift 2 ;;
      *) echo "publish: unknown option $1" >&2; exit 2 ;;
    esac
  done
  [ -n "$ver" ] || ver=$(version)
  [[ $volume =~ ^[A-Za-z0-9][A-Za-z0-9_.-]*$ ]] || { echo "bad volume name: $volume" >&2; exit 2; }
  [ -d "$rel/downloads/$ver" ] || { echo "$ver is not staged in $rel/ (run ./build.sh release first)" >&2; exit 1; }
  command -v docker >/dev/null || { echo "docker is required to publish" >&2; exit 1; }
  docker volume inspect "$volume" >/dev/null 2>&1 || {
    echo "volume $volume does not exist: start the site first (its compose stack creates it)" >&2; exit 1; }
  if volume_has "$volume" "$ver"; then
    echo "$ver is already published in $volume; a published version is never replaced (bump the version)" >&2
    exit 1
  fi
  # The tar holds this version's files plus the current api/ and updates/ (derived from all staged releases).
  tar -C "$rel" -cf - "downloads/$ver" api updates | docker run --rm -i --network none -v "$volume:/dest" "$ALPINE" sh -eu -c '
    v="$1"
    mkdir -p /in && tar -C /in -xf -
    [ ! -e "/dest/downloads/$v" ] || { echo "already published: $v" >&2; exit 1; }
    mkdir -p /dest/downloads /dest/api
    cp -R "/in/downloads/$v" "/dest/downloads/.$v.tmp"
    mv "/dest/downloads/.$v.tmp" "/dest/downloads/$v"
    cp /in/api/releases.json /dest/api/.releases.json.tmp
    mv /dest/api/.releases.json.tmp /dest/api/releases.json
    for f in $(cd /in && find updates -name "*.json"); do
      mkdir -p "/dest/$(dirname "$f")"
      cp "/in/$f" "/dest/$f.tmp"
      mv "/dest/$f.tmp" "/dest/$f"
    done
    chmod -R a+rX /dest' sh "$ver"
  echo "published Plexdio $ver to volume $volume"
}

release() {
  local channel=stable released="" volume=$DEFAULT_VOLUME publish_it=1 rel=releases android=1 linux=1
  while [ $# -gt 0 ]; do
    case "$1" in
      --channel) channel=$2; shift 2 ;;
      --released) released=$2; shift 2 ;;
      --volume) volume=$2; shift 2 ;;
      --no-publish) publish_it=0; shift ;;
      --no-android) android=0; shift ;;
      --no-linux) linux=0; shift ;;
      --releases-dir) rel=$2; shift 2 ;;
      *) echo "release: unknown option $1" >&2; exit 2 ;;
    esac
  done
  local ver; ver=$(version)
  if [ -e "$rel/downloads/$ver" ]; then
    echo "Plexdio $ver is already released ($rel/downloads/$ver). Bump [workspace.package] version in Cargo.toml" >&2
    echo "and add a CHANGELOG section for it; to publish the existing $ver elsewhere use ./build.sh publish." >&2
    exit 1
  fi
  $PY notes CHANGELOG.md "$ver" > /dev/null   # fails early without a CHANGELOG section
  [ -n "$released" ] || released=$($PY date CHANGELOG.md "$ver")
  local iscc="${ISCC:-$HOME/.wine/drive_c/is7/ISCC.exe}"
  [ -f "$iscc" ] || { echo "Inno Setup not found at $iscc (set ISCC=…/ISCC.exe; see README, Releasing)" >&2; exit 1; }
  if [ "$android" = 1 ] && [ ! -f "$SIGNING_ENV" ] && [ -z "${PLEXDIO_KEYSTORE:-}" ]; then
    echo "the Android release key is missing: $SIGNING_ENV (set PLEXDIO_SIGNING_ENV, or --no-android)" >&2; exit 1
  fi
  echo "== Plexdio $ver ($channel, $released)"

  build_exe
  local linux_pkg="" apk_pkg=()
  if [ "$linux" = 1 ]; then
    build_linux
    linux_pkg="dist/Plexdio-$ver-linux-x64.tar.gz"
  fi
  if [ "$android" = 1 ]; then
    build_android release
    apk_pkg=("$APK")
  fi
  local stage; stage=$(mktemp -d "${TMPDIR:-/tmp}/plexdio-release.XXXXXX")
  trap 'rm -rf "$stage"; trap - RETURN' RETURN
  mkdir -p "$stage/pkg" "$stage/out"
  cp "$EXE" "$stage/pkg/plexdio.exe"
  cp LICENSE "$stage/pkg/LICENSE.txt"
  sed "s/@VERSION@/$ver/g" tools/portable-readme.txt | sed 's/$/\r/' > "$stage/pkg/README.txt"
  # Portable marker (as Screvia's zip): settings and caches go to Data\ next to plexdio.exe.
  : > "$stage/pkg/portable"
  local zip="$stage/out/Plexdio-$ver-win-x64-portable.zip"
  $PY zip "$zip" "$stage/pkg" Plexdio "$released"

  # The installer gets the same files without the marker (it writes its own "installed" marker).
  mkdir -p "$stage/setup-src"
  cp "$stage/pkg/plexdio.exe" "$stage/pkg/README.txt" "$stage/pkg/LICENSE.txt" "$stage/setup-src/"
  WINEDEBUG=-all wine "$iscc" /Qp "/DSourceDir=$(winepath -w "$stage/setup-src")" "/DAppVersion=$ver" \
    "/O$(winepath -w "$stage/out")" "$(winepath -w installer/plexdio.iss)"
  local setup="$stage/out/Plexdio-$ver-win-x64-setup.exe"
  [ -f "$setup" ] || { echo "the installer was not built" >&2; exit 1; }

  $PY notes CHANGELOG.md "$ver" > "$stage/notes.md"
  $PY stage "$rel" "$ver" "$channel" "$released" "$stage/notes.md" "$setup" "$zip" "$linux_pkg" "${apk_pkg[@]}"
  mkdir -p dist
  cp "$rel/downloads/$ver/"*.exe "$rel/downloads/$ver/"*.zip dist/
  cp "$rel/downloads/$ver/SHA256SUMS" "dist/SHA256SUMS"
  cp "$EXE" dist/plexdio.exe
  echo "staged in $rel/downloads/$ver and dist/"
  if [ "$publish_it" = 1 ]; then
    publish --volume "$volume" --version "$ver" --releases-dir "$rel"
  else
    echo "not published (--no-publish): ./build.sh publish --volume NAME"
  fi
}

case "${1:-dist}" in
  test) cargo test --workspace ;;
  dist)
    build_exe
    mkdir -p dist
    cp "$EXE" dist/plexdio.exe
    cp assets/icon.ico dist/plexdio.ico
    ;;
  linux) build_linux ;;
  android) build_android ;;
  all)
    "$0" dist
    build_linux
    build_android
    ;;
  release) shift; release "$@" ;;
  publish) shift; publish "$@" ;;
  *) echo "usage: $0 [dist|test|linux|android|all|release [options]|publish [options]]" >&2; exit 2 ;;
esac
