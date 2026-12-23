#!/bin/bash
# Builds ONNX Runtime 1.32.0 for the Mac from Microsoft's source, without the code that reports usage to
# Microsoft. Same results bit for bit and same speed as the official library (checked on the live engine).
# About 25 minutes. Needs the Command Line Tools and tools/ml/.venv (cmake, ninja: `uv pip install cmake ninja`).
#   tools/onnxruntime/build-macos.sh WORK_FOLDER
set -euo pipefail
work="${1:?name a folder with 5 GB of room}"
root="$(cd "$(dirname "$0")/../.." && pwd)"
export PATH="$root/tools/ml/.venv/bin:$PATH" CMAKE_POLICY_VERSION_MINIMUM=3.5 MACOSX_DEPLOYMENT_TARGET=14.0
mkdir -p "$work"
[ -d "$work/source" ] || git clone -q --depth 1 --branch v1.32.0 https://github.com/microsoft/onnxruntime.git "$work/source"
cd "$work/source"
# On the Mac, networks that opened at the same moment could get each other's weights, without an error: folders.patch says why.
patch -p1 -N -r - < "$root/tools/onnxruntime/folders.patch" || grep -q dirname_r onnxruntime/core/platform/path_lib.cc
nice -n 15 python tools/ci_build/build.py --build_dir "$work/build" --config Release --build_shared_lib --parallel 3 \
  --use_coreml --no_telemetry --skip_tests --compile_no_warning_as_error --cmake_generator Ninja --osx_arch arm64 \
  --cmake_extra_defines onnxruntime_BUILD_UNIT_TESTS=OFF
out="$root/vendor/onnxruntime/macos-arm64"
mkdir -p "$out"
cp "$work/build/Release/libonnxruntime.1.32.0.dylib" "$out/libonnxruntime.dylib"
cp LICENSE ThirdPartyNotices.txt "$out/"
strip -x "$out/libonnxruntime.dylib"
codesign -f -s - "$out/libonnxruntime.dylib"
if strings -a "$out/libonnxruntime.dylib" | grep -qE 'events\.data\.microsoft|OneCollector'; then
  echo "error: the reporting code is still in there" >&2; exit 1
fi
if nm -u "$out/libonnxruntime.dylib" | grep -q '_dirname$'; then
  echo "error: built without folders.patch" >&2; exit 1
fi
echo "ready: $out/libonnxruntime.dylib"
