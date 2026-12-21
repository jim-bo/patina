#!/usr/bin/env bash
# Usage counts from the view-only site (src/usage.js), from Workers
# Analytics Engine's SQL API.
#
#   CLOUDFLARE_ACCOUNT_ID=... CLOUDFLARE_API_TOKEN=... scripts/usage.sh [DAYS] [BY]
#
# DAYS: how far back (default 7, at most 90, which is how long rows are
# kept). BY: what to break the counts down by, besides the event: slide
# (default), day, page, country, device or detail.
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
  *) echo "BY is one of slide, day, page, country, device, detail" >&2; exit 2 ;;
esac
sql="SELECT blob1 AS event, $col, SUM(_sample_interval) AS count
FROM patina_usage
WHERE timestamp > NOW() - INTERVAL '$days' DAY
GROUP BY event, $group
ORDER BY event, count DESC
FORMAT TabSeparatedWithNames"
curl -fsS "https://api.cloudflare.com/client/v4/accounts/${CLOUDFLARE_ACCOUNT_ID:?}/analytics_engine/sql" \
  -H "Authorization: Bearer ${CLOUDFLARE_API_TOKEN:?}" --data-binary "$sql" | column -t -s $'\t'
