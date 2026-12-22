#!/bin/sh
# The handwriting fonts (OFL-1.1 or Apache-2.0), from npm, into $PHI_PILOT/fonts.
set -e
d="${PHI_PILOT:-/tmp/phi-pilot}/fonts"; mkdir -p "$d"; cd "$d"
for p in caveat covered-by-your-grace gochi-hand nanum-pen-script permanent-marker reenie-beanie rock-salt shadows-into-light; do
  curl -sSf "https://registry.npmjs.org/@fontsource/$p/-/$p-5.3.1.tgz" |
    tar xz --wildcards --transform "s,^package,$p," 'package/files/*latin-400-normal.woff' package/LICENSE
done
