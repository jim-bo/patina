#!/usr/bin/env bash
# Usage counts from the view-only site (src/usage.js), from Workers
# Analytics Engine's SQL API.
#
#   CLOUDFLARE_ACCOUNT_ID=... CLOUDFLARE_API_TOKEN=... scripts/usage.sh [DAYS] [BY]
#
# DAYS: how far back (default 7, at most 90, which is how long rows are
# kept). BY: what to break the counts down by, besides the event: slide
# (default), day, page, country, device or detail; or `area`, the parts of
# each slide people looked at longest: an area is 512 * 2^zoom slide pixels
# square, so it starts at x = col * 512 * 2^zoom.
# The token needs "Account Analytics: Read".
set -euo pipefail
days=${1:-7}
by=${2:-slide}
[[ $days =~ ^[0-9]+$ ]] || { echo "DAYS must be a number" >&2; exit 2; }
case $by in
  slide) col="blob2 AS project, blob3 AS slide" group="project, slide" ;;
  day) col="toStartOfInterval(timestamp, INTERVAL '1' DAY) AS day" group="day" ;;
  page) col="blob4 AS page" group="page" ;;
  country) col="blob5 AS country" group="country" ;;
  device) col="blob6 AS device" group="device" ;;
  detail) col="blob7 AS detail" group="detail" ;;
  area) ;;
  *) echo "BY is one of slide, day, page, country, device, detail, area" >&2; exit 2 ;;
esac
# Analytics Engine has no TabSeparatedWithNames, so the header is ours.
if [ "$by" = area ]; then
  header="project slide channels zoom col row seconds looks"
  sql="SELECT blob2 AS project, blob3 AS slide, blob7 AS channels, double2 AS zoom, double3 AS col, double4 AS row,
  SUM(double5 * _sample_interval) AS seconds, SUM(_sample_interval) AS looks
FROM patina_usage
WHERE blob1 = 'look' AND timestamp > NOW() - INTERVAL '$days' DAY
GROUP BY project, slide, channels, zoom, col, row
ORDER BY project, slide, seconds DESC
FORMAT TabSeparated"
else
  header="event ${group//,/} count"
  sql="SELECT blob1 AS event, $col, SUM(_sample_interval) AS count
FROM patina_usage
WHERE blob1 != 'look' AND timestamp > NOW() - INTERVAL '$days' DAY
GROUP BY event, $group
ORDER BY event, count DESC
FORMAT TabSeparated"
fi
rows=$(curl -sS --fail-with-body "https://api.cloudflare.com/client/v4/accounts/${CLOUDFLARE_ACCOUNT_ID:?}/analytics_engine/sql" \
  -H "Authorization: Bearer ${CLOUDFLARE_API_TOKEN:?}" --data-binary "$sql") || { echo "$rows" >&2; exit 1; }
{ tr ' ' '\t' <<<"$header"; echo "$rows"; } | awk -F'\t' -v OFS='\t' '{ for (i = 1; i <= NF; i++) if ($i == "") $i = "-"; print }' |
  if command -v column >/dev/null; then column -t -s $'\t'; else cat; fi
