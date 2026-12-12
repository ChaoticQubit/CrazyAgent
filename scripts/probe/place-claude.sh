#!/usr/bin/env bash
set -euo pipefail
prefix="$1"
if [ -d "$prefix/lib/node_modules/@anthropic-ai/claude-code" ]; then
  pkg="$prefix/lib/node_modules/@anthropic-ai/claude-code"
else
  pkg="$prefix/node_modules/@anthropic-ai/claude-code"
fi
key="$(node -p "process.platform + '-' + process.arch")"
case "$key" in
  win32-*) exe=claude.exe ;;
  *) exe=claude ;;
esac
src="$pkg/node_modules/@anthropic-ai/claude-code-$key/$exe"
dest="$pkg/bin/claude.exe"
test -f "$src" || { echo "FAIL no platform binary at $src"; exit 1; }
test "$(wc -c < "$dest")" -lt 4096 || { echo "FAIL dest is not the placeholder"; exit 1; }
cp -f "$src" "$dest"
case "$key" in win32-*) ;; *) chmod 755 "$dest" ;; esac
echo "placed $key $(wc -c < "$dest") bytes"
if command -v sha256sum >/dev/null; then sha256sum "$dest"; else shasum -a 256 "$dest"; fi
