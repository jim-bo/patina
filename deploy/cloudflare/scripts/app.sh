#!/usr/bin/env bash
# Lays out the site's /app/ from scripts/build-web.sh's output: the HTML
# shell (the viewer people use, laptop and phone) becomes /app/ itself,
# and trunk's page, the classic all-egui viewer, moves to
# /app/classic.html. The shell finds the wasm there.
#
#   deploy/cloudflare/scripts/app.sh crates/patina-app/dist deploy/cloudflare/public/app
set -euo pipefail
dist=${1:?the web build (crates/patina-app/dist, with shell/ inside)}
out=${2:?where /app/ goes}
[ -f "$dist/index.html" ] && [ -f "$dist/shell/index.html" ] || {
  echo "$dist needs index.html and shell/index.html (run scripts/build-web.sh)" >&2
  exit 1
}
rm -rf "$out"
cp -r "$dist" "$out"
mv "$out/index.html" "$out/classic.html"
cp "$out/shell/index.html" "$out/index.html"
# This site counts usage (public/track.js) and says so; the shell counts
# nothing, and shows no notice, without this line, as on any Patina server.
sed -i.bak 's#</head>#<meta name="patina:usage" content="/track.js"></head>#' "$out/index.html"
rm "$out/index.html.bak"
grep -q 'patina:usage' "$out/index.html" || { echo "no </head> in the shell's page" >&2; exit 1; }
# WebMCP is a trial in Chrome, on for a site whose pages carry its token:
# the front page's, here too.
trial=$(grep -o '<meta http-equiv="origin-trial"[^>]*>' "$(dirname "$0")/../public/index.html") || { echo "no origin-trial token on the front page" >&2; exit 1; }
for page in index.html classic.html; do
  sed -i.bak "s#</head>#$trial</head>#" "$out/$page"
  rm "$out/$page.bak"
  grep -q 'http-equiv="origin-trial"' "$out/$page" || { echo "no </head> in $page" >&2; exit 1; }
done
