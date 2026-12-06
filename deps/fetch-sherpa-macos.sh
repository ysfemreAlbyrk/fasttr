#!/bin/sh
# Fetch the sherpa-onnx v2.0.3 osx-arm64 shared libs into deps/.
# Matches the Windows package already vendored here — build.rs picks the
# right one per target. Run once after cloning on macOS.
set -e
cd "$(dirname "$0")"
PKG="sherpa-onnx-v2.0.3-osx-arm64-shared-lib"
URL="https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.3/$PKG.tar.bz2"
if [ -f "$PKG/lib/libsherpa-onnx-c-api.dylib" ]; then
    echo "sherpa osx-arm64 libs already present"
    exit 0
fi
echo "downloading $URL"
curl -L -o "$PKG.tar.bz2" "$URL"
tar -xjf "$PKG.tar.bz2"
rm "$PKG.tar.bz2"
echo "done: $PKG/lib"
