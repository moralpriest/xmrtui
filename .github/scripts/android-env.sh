#!/bin/sh
# Point cargo, cc and cmake at the Android NDK for aarch64-linux-android,
# API 24, by appending to $GITHUB_ENV. RandomX builds through cmake, so it
# gets a toolchain file; everything else goes through cc.
set -eu

ndk="${ANDROID_NDK_LATEST_HOME:-${ANDROID_NDK_HOME:-}}"
if [ -z "$ndk" ] || [ ! -d "$ndk" ]; then
  echo "no Android NDK: set ANDROID_NDK_LATEST_HOME or ANDROID_NDK_HOME" >&2
  exit 1
fi
bin="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
toolchain="${RUNNER_TEMP:?}/android-arm64.cmake"

cat > "$toolchain" <<EOF
set(ANDROID_ABI arm64-v8a)
set(ANDROID_PLATFORM android-24)
include($ndk/build/cmake/android.toolchain.cmake)
EOF

{
  echo "ANDROID_NDK_HOME=$ndk"
  echo "ANDROID_LLVM_BIN=$bin"
  echo "CC_aarch64_linux_android=$bin/aarch64-linux-android24-clang"
  echo "CXX_aarch64_linux_android=$bin/aarch64-linux-android24-clang++"
  echo "AR_aarch64_linux_android=$bin/llvm-ar"
  echo "CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$bin/aarch64-linux-android24-clang"
  echo "CMAKE_TOOLCHAIN_FILE_aarch64_linux_android=$toolchain"
} >> "${GITHUB_ENV:?}"
