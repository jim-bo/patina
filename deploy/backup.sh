#!/usr/bin/env bash
# Nightly backup of a Patina server's data folder to Cloudflare R2 (or any
# S3-compatible store), with consistent copies of the live databases.
#
#   deploy/backup.sh DATA_DIR rclone-remote:bucket/path
#
# Needs sqlite3 and rclone (configure the R2 remote with `rclone config`;
# docs/deploy.md shows how). Run it from cron, for example:
#   17 3 * * * /opt/patina/deploy/backup.sh /opt/patina/data r2:patina-backups/nightly
# Keeps one folder per weekday, so a week of history, overwritten weekly.
#
# DICOM files and de-identified copies are too big to keep seven times. They
# go to files/ once, and each night only what is new is sent. What was
# deleted or replaced on the server since the night before moves to
# files-removed/<weekday>/ and is gone a week later, so a file deleted here
# does not stay in the backup for good.
#
# If the server keeps its records in a database ([database] in server.toml),
# say in PATINA_DUMP which command prints a copy of it, such as
#   docker compose -f /opt/patina/compose.yaml exec -T database pg_dump -U patina -Fc patina
# It goes to database.dump. If that database is backed up elsewhere, say so
# with PATINA_DUMP=elsewhere.
#
# Slides that Patina reads where they lie (slide folders, buckets) are not in
# the data folder, and not in this backup.
set -euo pipefail

DATA=${1:?data folder}
DEST=${2:?rclone destination, such as r2:patina-backups/nightly}
SNAP=$(mktemp -d)
trap 'rm -rf "$SNAP"' EXIT

# SQLite's online backup gives a consistent copy while the server runs:
# server.db, the job list, the access log and every project file.
mkdir -p "$SNAP/projects"
if [ -f "$DATA/server.db" ]; then
  sqlite3 "$DATA/server.db" ".backup '$SNAP/server.db'"
elif [ -z "${PATINA_DUMP:-}" ]; then
  echo "backup: no server.db in $DATA. If the records are in a database, set PATINA_DUMP (see the start of this script)" >&2
  exit 1
fi
for f in access.db jobs.db; do
  [ -f "$DATA/$f" ] || continue
  sqlite3 "$DATA/$f" ".backup '$SNAP/$f'"
done
if [ -d "$DATA/projects" ]; then
  for f in "$DATA"/projects/*; do
    [ -f "$f" ] || continue
    # What SQLite keeps beside an open project; .backup reads it by itself.
    case $f in *-wal | *-shm | *-journal) continue ;; esac
    sqlite3 "$f" ".backup '$SNAP/projects/$(basename "$f")'"
  done
fi
# Settings and the theme (small files, copied as they are). Secrets such as
# auth0.secret are left out: keep those in a password manager.
cp "$DATA"/server.toml "$SNAP/" 2>/dev/null || true
[ -d "$DATA/theme" ] && cp -r "$DATA/theme" "$SNAP/"

# The archive's index. The files it lists are sent below.
if [ -f "$DATA/dicom/index.db" ]; then
  mkdir -p "$SNAP/dicom"
  sqlite3 "$DATA/dicom/index.db" ".backup '$SNAP/dicom/index.db'"
fi

DAY=$(date -u +%a)
rclone delete "$DEST/files-removed/$DAY" --s3-no-check-bucket 2>/dev/null || true
# Beside a database, long pieces of the records are files, each with a name
# that is never used again. The ones there are sent first, and the ones made
# until the database was copied after it, so that every file the copy names
# is in the backup.
pieces() {
  [ -d "$DATA/files" ] || return 0
  rclone "$1" "$DATA/files" "$DEST/files/files" --s3-no-check-bucket --exclude '*.part' "${@:2}"
}
pieces sync --backup-dir "$DEST/files-removed/$DAY/files"
if [ -n "${PATINA_DUMP:-}" ] && [ "$PATINA_DUMP" != elsewhere ]; then
  bash -c "$PATINA_DUMP" >"$SNAP/database.dump"
fi
pieces copy
# Files after the databases were copied, so that every file a database names
# is there. Half-written files and the public IDC index are left out.
for d in dicom deidentified; do
  [ -d "$DATA/$d" ] || continue
  rclone sync "$DATA/$d" "$DEST/files/$d" --s3-no-check-bucket \
    --backup-dir "$DEST/files-removed/$DAY/$d" \
    --exclude '/index.db*' --exclude '/idc/**' --exclude '*.part'
done
rclone sync "$SNAP" "$DEST/$DAY" --s3-no-check-bucket
echo "Backed up $DATA to $DEST/$DAY"
