#!/usr/bin/env bash
# The speech engine for Linux, as fetch-transcribe.ps1 for Windows: pinned, checked, and unpacked to
# clients/app/transcribe-linux. Run it once before building the app.
set -euo pipefail
version=0.6.0
url=https://registry.npmjs.org/@transcribe-cpp/linux-x64-cpu-vulkan/-/linux-x64-cpu-vulkan-$version.tgz
sha512=e263U+LEvahKQS907B+/gKymIQf0Znl8VzkD2VpJlkzYCj1W6dIkzr7qZcoy/EmKgmEg2g0xqapTZ0OrudIbUA==
dest=$(cd "$(dirname "$0")" && pwd)/transcribe-linux
if [ -f "$dest/libtranscribe.so" ] && [ "$(cat "$dest/VERSION")" = "$sha512" ]; then
  echo "Transcribe engine $version already in place"
  exit 0
fi
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
curl -fsSL "$url" -o "$tmp/engine.tgz"
got=$(openssl dgst -sha512 -binary "$tmp/engine.tgz" | base64 -w0)
[ "$got" = "$sha512" ] || { echo "transcribe engine: the download does not match its pinned sha512 (got $got)" >&2; exit 1; }
tar -xzf "$tmp/engine.tgz" -C "$tmp"
mkdir -p "$dest"
cp -a "$tmp"/package/*.so* "$tmp/package/licenses" "$dest/"
[ -f "$dest/libtranscribe.so" ] || { echo "transcribe engine: libtranscribe.so is not in the package" >&2; exit 1; }
printf %s "$sha512" >"$dest/VERSION"
echo "Transcribe engine $version -> $dest"
