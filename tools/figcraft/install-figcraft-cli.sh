#!/usr/bin/env sh
# Install the pinned figcraft-cli release for the native FigCraft trial.
#
# Downloads the asset named in tools/figcraft/figcraft-cli.lock.json into
# target/figcraft-cli/<version>/, verifies its SHA-256 against the lock file
# and prints the absolute path of the binary. The lock file's digest was
# checked against the release's signed SHA256SUMS.txt. macOS only: FigCraft
# publishes figcraft-cli as a macOS universal archive.
set -eu
cd "$(git rev-parse --show-toplevel)"
lock=tools/figcraft/figcraft-cli.lock.json
field() {
  sed -n "s/^  \"$1\": \"\\(.*\\)\",\{0,1\}$/\\1/p" "$lock"
}
version=$(field version)
url=$(field url)
expected=$(field sha256)
binary=$(field binary)
asset=$(field asset)
if [ "$(uname -s)" != Darwin ]; then
  echo "figcraft-cli $version is published for macOS only" >&2
  exit 3
fi
directory="target/figcraft-cli/$version"
mkdir -p "$directory"
archive="$directory/$asset"
if [ ! -f "$archive" ]; then
  curl --fail --location --silent --show-error --proto '=https' --tlsv1.2 \
    --output "$archive.partial" "$url"
  mv "$archive.partial" "$archive"
fi
observed=$(shasum -a 256 "$archive" | cut -d ' ' -f 1)
if [ "$observed" != "$expected" ]; then
  echo "checksum mismatch for $archive: $observed" >&2
  rm -f "$archive"
  exit 1
fi
if [ ! -x "$directory/$binary" ]; then
  unzip -q -o "$archive" -d "$directory"
fi
"$directory/$binary" --version >&2
printf '%s\n' "$PWD/$directory/$binary"
