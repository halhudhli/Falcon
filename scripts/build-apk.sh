#!/usr/bin/env bash
# Falcon APK build (CI-friendly): Rust cdylib + Java PlayerActivity, packaged
# with aapt2/d8/zipalign/apksigner. No Gradle, no local toolchain paths.
# Usage: scripts/build-apk.sh <arm64-v8a|x86_64> <output.apk>
set -euo pipefail
ABI="${1:?abi required}"; OUT_APK="${2:?output apk required}"
APP="$(cd "$(dirname "$0")/.." && pwd)"
ANDROID_HOME="${ANDROID_HOME:-${ANDROID_SDK_ROOT:?ANDROID_HOME not set}}"
NDK="${ANDROID_NDK_HOME:-$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -1)}"
BT="$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)"
PLATFORM="$(ls -d "$ANDROID_HOME"/platforms/android-* | sort -V | tail -1)"
LLVM="$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin"
OUT="$APP/build-$ABI"; mkdir -p "$OUT"

case "$ABI" in
  arm64-v8a) TARGET=aarch64-linux-android; CLANG=aarch64-linux-android26-clang ;;
  x86_64)    TARGET=x86_64-linux-android;  CLANG=x86_64-linux-android26-clang ;;
  *) echo "unknown abi $ABI" >&2; exit 1 ;;
esac
TRIPLE_UC="$(echo "$TARGET" | tr 'a-z-' 'A-Z_')"
export "CARGO_TARGET_${TRIPLE_UC}_LINKER=$LLVM/$CLANG"
export "CC_$(echo "$TARGET" | tr '-' '_')=$LLVM/$CLANG"
export "AR_$(echo "$TARGET" | tr '-' '_')=$LLVM/llvm-ar"
export "CFLAGS_$(echo "$TARGET" | tr '-' '_')=--sysroot=$NDK/toolchains/llvm/prebuilt/linux-x86_64/sysroot"

cd "$APP"
# Link libc++_shared explicitly so it lands in DT_NEEDED; bundling the .so
# alone is not enough, the loader never loads an unreferenced library and
# std::__ndk1 symbols stay missing at dlopen.
export RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-Wl,--no-as-needed -C link-arg=-lc++_shared"
cargo build --release --target "$TARGET" --lib

mkdir -p "$OUT/classes" "$OUT/dex"
javac -source 17 -target 17 -cp "$PLATFORM/android.jar" \
  -d "$OUT/classes" android/java/com/halhudhli/falcon/PlayerActivity.java \
  android/java/com/halhudhli/falcon/BugReport.java
"$BT/d8" --release --min-api 26 --output "$OUT/dex" $(find "$OUT/classes" -name '*.class')

"$BT/aapt2" compile --dir android/res -o "$OUT/res.zip"
"$BT/aapt2" link -o "$OUT/falcon-unsigned.apk" \
  -I "$PLATFORM/android.jar" \
  --manifest android/AndroidManifest.xml \
  --min-sdk-version 26 --target-sdk-version 35 \
  --version-code 2 --version-name 1.0.1 \
  "$OUT/res.zip"

mkdir -p "$OUT/stage/lib/$ABI"
cp "target/$TARGET/release/libfalcon.so" "$OUT/stage/lib/$ABI/"
# libfalcon.so links libc++ symbols (e.g. std::__ndk1::__hash_memory) that
# Android does not provide; bundle the NDK shared STL beside it or the app
# dies at dlopen before android_main (root cause of the v1 no-launch).
cp "$NDK/toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/lib/$TARGET/libc++_shared.so" \
  "$OUT/stage/lib/$ABI/"
cp "$OUT/dex/classes.dex" "$OUT/stage/"
(cd "$OUT/stage" && zip -q -0 -r "$OUT/falcon-unsigned.apk" lib classes.dex)
"$BT/zipalign" -f -p 4 "$OUT/falcon-unsigned.apk" "$OUT/falcon-aligned.apk"

# CI signing: ephemeral debug-grade key generated per run (never committed).
KS="$OUT/ci.keystore"
if [ ! -f "$KS" ]; then
  keytool -genkeypair -keystore "$KS" -alias falcon-ci -keyalg RSA -keysize 2048 \
    -validity 3650 -storepass falcon-ci -keypass falcon-ci \
    -dname "CN=Falcon CI, O=halhudhli, C=SA" >/dev/null
fi
"$BT/apksigner" sign --ks "$KS" --ks-pass pass:falcon-ci --key-pass pass:falcon-ci \
  --out "$OUT_APK" "$OUT/falcon-aligned.apk"
"$BT/apksigner" verify --verbose "$OUT_APK"
"$BT/aapt2" dump badging "$OUT_APK" | head -8
ls -lh "$OUT_APK"; echo "APK_OK $ABI"
