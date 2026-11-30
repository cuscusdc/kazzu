#!/usr/bin/env bash
# Build a separately installable arm64 APK of the Kazzu Universal interface.
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo"
sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/.local/share/android-sdk}}"
if [[ ! -d "$sdk" && -d "$HOME/Android/Sdk" ]]; then sdk="$HOME/Android/Sdk"; fi
latest_dir() { find "$1" -mindepth 1 -maxdepth 1 -type d 2>/dev/null | sort -V | tail -n 1; }
bt="$(latest_dir "$sdk/build-tools")"
platform="$(latest_dir "$sdk/platforms")/android.jar"
ndk="${ANDROID_NDK_HOME:-$(latest_dir "$sdk/ndk")}"
toolchain="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
clang="$toolchain/aarch64-linux-android26-clang"
[[ -f "$platform" && -x "$bt/aapt2" && -x "$clang" ]] || {
    echo "Instale uma plataforma Android, build-tools e NDK no SDK em: $sdk" >&2
    exit 1
}

out="${1:-$repo/target/android/demo}"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
export ANDROID_HOME="$sdk" ANDROID_SDK_ROOT="$sdk" ANDROID_NDK_HOME="$ndk"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$clang"
export CC_aarch64_linux_android="$clang" CXX_aarch64_linux_android="$clang++"
export AR_aarch64_linux_android="$toolchain/llvm-ar"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$repo/target}"
cargo build --locked -p kazzu-universal-demo --lib --target aarch64-linux-android --release \
    --config 'profile.release.strip="symbols"'

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/java" "$work/dex"
javac --release 8 -classpath "$platform" -d "$work/java" android/universal-demo-src/app/kazzu/universal/demo/*.java
mapfile -t java_classes < <(find "$work/java" -name '*.class')
"$bt/d8" --lib "$platform" --min-api 26 --output "$work/dex" "${java_classes[@]}"
"$bt/aapt2" compile --dir android/universal-demo-res -o "$work/resources.zip"
"$bt/aapt2" link -o "$work/base.apk" -I "$platform" --manifest android/UniversalDemoManifest.xml \
    --version-code 1 --version-name 0.1-demo -R "$work/resources.zip" --auto-add-overlay
so="$CARGO_TARGET_DIR/aarch64-linux-android/release/libkazzu_universal_demo.so"
python3 -I - "$work/base.apk" "$so" "$work/dex/classes.dex" <<'PY'
import sys
from zipfile import ZIP_STORED, ZipFile

with ZipFile(sys.argv[1], "a") as apk:
    apk.write(sys.argv[3], "classes.dex")
    apk.write(sys.argv[2], "lib/arm64-v8a/libkazzu_universal_demo.so", ZIP_STORED)
PY
"$bt/zipalign" -f -P 16 4 "$work/base.apk" "$work/aligned.apk"

signing_dir="$CARGO_TARGET_DIR/android/universal-demo-signing"
mkdir -p "$signing_dir"
keystore="$signing_dir/debug.p12"
password="$signing_dir/debug.pass"
if [[ ! -f "$keystore" ]]; then
    (
        umask 077
        openssl rand -base64 24 > "$password"
        keytool -genkeypair -keystore "$keystore" -storetype PKCS12 -storepass:file "$password" \
            -alias kazzu-demo -keyalg RSA -keysize 2048 -validity 3650 -dname "CN=Kazzu Universal Demo"
    )
fi
apk="kazzu-universal-demo-arm64.apk"
"$bt/apksigner" sign --ks "$keystore" --ks-key-alias kazzu-demo --ks-pass "file:$password" \
    --v4-signing-enabled false --out "$work/$apk" "$work/aligned.apk"
"$bt/apksigner" verify --verbose "$work/$apk"
"$bt/zipalign" -c -P 16 4 "$work/$apk"
mv "$work/$apk" "$out/$apk"
printf 'APK: %s\n' "$out/$apk"
