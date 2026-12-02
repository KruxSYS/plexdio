#!/usr/bin/env bash
# Installs what `./build.sh android` needs, at pinned versions. Safe to run again (skips what is there).
#
#   tools/setup-android.sh            installs into $PLEXDIO_ANDROID_SDK (default /work/toolchains/android-sdk)
#   eval "$(tools/setup-android.sh --env)"   prints the exports for the current shell
#
# Needs: JDK 17+ (java on PATH), Android cmdline-tools (sdkmanager on PATH, or $ANDROID_HOME/cmdline-tools/latest),
# rustup and cargo. The SDK root holds: platform-tools, platforms;android-36, build-tools;36.1.0 and the NDK.
# Gradle itself comes from the wrapper in android/ (downloaded on first use into ~/.gradle).
set -euo pipefail

NDK_VERSION=28.2.13676358        # NDK r28c: 16 KB page alignment by default (Android 15+ devices)
PLATFORM=android-36              # compileSdk / targetSdk
BUILD_TOOLS=36.1.0
CARGO_NDK_VERSION=3.5.4
RUST_TARGETS=(aarch64-linux-android x86_64-linux-android)
SDK=${PLEXDIO_ANDROID_SDK:-/work/toolchains/android-sdk}

print_env() {
  echo "export ANDROID_HOME=$SDK"
  echo "export ANDROID_SDK_ROOT=$SDK"
  echo "export ANDROID_NDK_HOME=$SDK/ndk/$NDK_VERSION"
}

if [ "${1:-}" = "--env" ]; then
  print_env
  exit 0
fi

sdkmanager=$(command -v sdkmanager || true)
if [ -z "$sdkmanager" ]; then
  for c in "${ANDROID_HOME:-}" /opt/android-sdk; do
    [ -n "$c" ] && [ -x "$c/cmdline-tools/latest/bin/sdkmanager" ] && sdkmanager="$c/cmdline-tools/latest/bin/sdkmanager" && break
  done
fi
[ -n "$sdkmanager" ] || { echo "sdkmanager not found: install the Android command-line tools first" >&2; exit 1; }
command -v java >/dev/null || { echo "java not found (JDK 17+ needed)" >&2; exit 1; }

mkdir -p "$SDK"
echo "== Android SDK in $SDK"
yes 2>/dev/null | "$sdkmanager" --sdk_root="$SDK" --licenses >/dev/null || true
want=("platform-tools" "platforms;$PLATFORM" "build-tools;$BUILD_TOOLS" "ndk;$NDK_VERSION")
missing=()
for p in "${want[@]}"; do
  dir="$SDK/${p//;//}"
  [ -d "$dir" ] || missing+=("$p")
done
if [ ${#missing[@]} -gt 0 ]; then
  echo "installing: ${missing[*]}"
  "$sdkmanager" --sdk_root="$SDK" --install "${missing[@]}"
else
  echo "SDK packages already installed"
fi

echo "== Rust targets"
rustup target add "${RUST_TARGETS[@]}"

echo "== cargo-ndk $CARGO_NDK_VERSION"
if cargo ndk --version 2>/dev/null | grep -q "$CARGO_NDK_VERSION"; then
  echo "already installed"
else
  cargo install cargo-ndk --version "$CARGO_NDK_VERSION" --locked
fi

echo
echo "Done. For ./build.sh android, export:"
print_env
