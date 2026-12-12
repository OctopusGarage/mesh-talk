#!/bin/sh
# Playwright's debugging pipe uses descriptors 3 and 4. Carry only that
# control channel over docker exec so the browser needs no management NIC.
set -eu
exec docker exec -i "$MESH_TALK_TEST_BROWSER" sh -ec '
  for chrome in /ms-playwright/chromium-*/chrome-linux*/chrome /usr/bin/chromium; do
    if [ -x "$chrome" ]; then
      exec "$chrome" "$@" 3<&0 4>&1 >&2
    fi
  done
  exit 127
' sh "$@" <&3 >&4
