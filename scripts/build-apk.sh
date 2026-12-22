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

# libmpv via mpv-android-lib (Maven Central, pinned + checksum-verified):
# native libs for this ABI, Kotlin wrapper classes, cacert + subfont assets.
MPV_VER=0.1.1
MPV_DIR="$OUT/mpv"; mkdir -p "$MPV_DIR"
MPV_AAR="$MPV_DIR/mpv-android-lib-android-$MPV_VER.aar"
if [ ! -f "$MPV_AAR" ]; then
  curl -fsSL -o "$MPV_AAR" \
    "https://repo1.maven.org/maven2/io/github/aryan447/mpv-android-lib-android/$MPV_VER/mpv-android-lib-android-$MPV_VER.aar"
fi
echo "6c3d3791cab0af9d58f94a26423a0407576ef22c0618e28dbbc99bd5b6932898  $MPV_AAR" | sha256sum -c - >/dev/null
for dep in \
  "org/jetbrains/kotlin/kotlin-stdlib/2.3.0/kotlin-stdlib-2.3.0.jar" \
  "org/jetbrains/kotlinx/kotlinx-coroutines-core-jvm/1.10.2/kotlinx-coroutines-core-jvm-1.10.2.jar" \
  "org/jetbrains/kotlinx/atomicfu-jvm/0.27.0/atomicfu-jvm-0.27.0.jar"; do
  f="$MPV_DIR/$(basename "$dep")"
  [ -f "$f" ] || curl -fsSL -o "$f" "https://repo1.maven.org/maven2/$dep"
done
(cd "$MPV_DIR" && unzip -o -q "$MPV_AAR" classes.jar "jni/$ABI/*" "assets/*")

mkdir -p "$OUT/classes" "$OUT/dex"
javac -source 17 -target 17 \
  -cp "$PLATFORM/android.jar:$MPV_DIR/classes.jar:$MPV_DIR/kotlin-stdlib-2.3.0.jar" \
  -d "$OUT/classes" android/java/com/halhudhli/falcon/PlayerActivity.java \
  android/java/com/halhudhli/falcon/HomeBg.java \
  android/java/com/halhudhli/falcon/SecureStore.java \
  android/java/com/halhudhli/falcon/ExitReasons.java \
  android/java/com/halhudhli/falcon/ShareUtil.java \
  android/java/com/halhudhli/falcon/EpisodeAlerts.java \
  android/java/com/halhudhli/falcon/EpisodeAlertReceiver.java \
  android/java/com/halhudhli/falcon/BootReceiver.java
"$BT/d8" --release --min-api 26 --output "$OUT/dex" \
  $(find "$OUT/classes" -name '*.class') \
  "$MPV_DIR/classes.jar" "$MPV_DIR/kotlin-stdlib-2.3.0.jar" \
  "$MPV_DIR/kotlinx-coroutines-core-jvm-1.10.2.jar" "$MPV_DIR/atomicfu-jvm-0.27.0.jar"

"$BT/aapt2" compile --dir android/res -o "$OUT/res.zip"
"$BT/aapt2" link -o "$OUT/falcon-unsigned.apk" \
  -I "$PLATFORM/android.jar" \
  --manifest android/AndroidManifest.xml \
  --min-sdk-version 26 --target-sdk-version 35 \
  --version-code "${FALCON_VERSION_CODE:-30001}" \
  --version-name "${FALCON_VERSION_NAME:-2.0.0}" \
  "$OUT/res.zip"

mkdir -p "$OUT/stage/lib/$ABI"
cp "target/$TARGET/release/libfalcon.so" "$OUT/stage/lib/$ABI/"
# libfalcon.so links libc++ symbols (e.g. std::__ndk1::__hash_memory) that
# Android does not provide; bundle the NDK shared STL beside it or the app
# dies at dlopen before android_main (root cause of the v1 no-launch).
cp "$NDK/toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/lib/$TARGET/libc++_shared.so" \
  "$OUT/stage/lib/$ABI/"
# libmpv + FFmpeg + JNI wrapper for this ABI (libc++_shared already staged).
cp "$MPV_DIR/jni/$ABI/"*.so "$OUT/stage/lib/$ABI/"
mkdir -p "$OUT/stage/assets"
cp "$MPV_DIR/assets/cacert.pem" "$MPV_DIR/assets/subfont.ttf" "$OUT/stage/assets/"
# Animated home background loop (silent H.264). Stored uncompressed
# below so AssetManager.openFd gives MediaPlayer a seekable fd.
cp assets/falcon-home-bg.mp4 "$OUT/stage/assets/"
# Player chrome fonts (HTML shape: Aref Ruqaa title, IBM Plex Arabic UI)
cp assets/fonts/ArefRuqaa-Bold.ttf assets/fonts/IBMPlexSansArabic-Regular.ttf assets/fonts/IBMPlexSansArabic-Bold.ttf "$OUT/stage/assets/"
cp "$OUT/dex/"*.dex "$OUT/stage/"
# Compress everything (extractNativeLibs=true, so native libs are extracted
# at install and need not be stored). Stored-only packaging made an 86MB APK;
# a truncated download of that size surfaces on the tablet as the generic
# "app not installed". Compressed it is ~36MB.
(cd "$OUT/stage" && zip -q -9 -r "$OUT/falcon-unsigned.apk" lib assets classes*.dex \
  -x "assets/falcon-home-bg.mp4" && zip -q -0 "$OUT/falcon-unsigned.apk" assets/falcon-home-bg.mp4)
"$BT/zipalign" -f -p 4 "$OUT/falcon-unsigned.apk" "$OUT/falcon-aligned.apk"

# Stable signing: keystore + password come from Falcon Actions secrets
# (FALCON_SIGNING_KEYSTORE_B64 / FALCON_SIGNING_PASSWORD), same key every
# build so updates install over previous versions. An ephemeral per-run
# key caused "app not installed" signature conflicts on the tablet.
# Fail closed in CI if the secrets are missing; local builds may opt in
# to an ephemeral key with FALCON_ALLOW_EPHEMERAL_SIGNING=1.
KS="$OUT/signing.keystore"
if [ -n "${FALCON_SIGNING_KEYSTORE_B64:-}" ] && [ -n "${FALCON_SIGNING_PASSWORD:-}" ]; then
  printf '%s' "$FALCON_SIGNING_KEYSTORE_B64" | base64 -d > "$KS"
  KS_PASS="$FALCON_SIGNING_PASSWORD"; KS_ALIAS=falcon
  echo "signing with stable Falcon key from secrets"
elif [ "${FALCON_ALLOW_EPHEMERAL_SIGNING:-}" = "1" ]; then
  echo "WARNING: ephemeral signing key, this APK will not update over others" >&2
  KS_PASS=falcon-ci; KS_ALIAS=falcon-ci
  if [ ! -f "$KS" ]; then
    keytool -genkeypair -keystore "$KS" -alias "$KS_ALIAS" -keyalg RSA -keysize 2048 \
      -validity 3650 -storepass "$KS_PASS" -keypass "$KS_PASS" \
      -dname "CN=Falcon CI, O=halhudhli, C=SA" >/dev/null
  fi
else
  echo "FALCON_SIGNING_KEYSTORE_B64/FALCON_SIGNING_PASSWORD missing; refusing ephemeral signing" >&2
  exit 1
fi
"$BT/apksigner" sign --ks "$KS" --ks-key-alias "$KS_ALIAS" \
  --ks-pass "pass:$KS_PASS" --key-pass "pass:$KS_PASS" \
  --v1-signing-enabled true --v2-signing-enabled true --v3-signing-enabled true \
  --out "$OUT_APK" "$OUT/falcon-aligned.apk"
rm -f "$KS"
"$BT/apksigner" verify --verbose --print-certs "$OUT_APK"
"$BT/zipalign" -c 4 "$OUT_APK" && echo "zipalign OK"
"$BT/aapt2" dump badging "$OUT_APK" | head -8
ls -lh "$OUT_APK"; echo "APK_OK $ABI"
