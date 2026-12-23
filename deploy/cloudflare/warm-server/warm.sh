#!/usr/bin/env bash
# Prepare the data catalog's slides for patina.bio on a Linux server
# (docs/view-only.md, "On a server"). Needs bash, internet access and disk
# space: no admin rights, no other software, no key. It downloads parts of
# public slides from Amazon S3 and writes one file per slide. It uploads
# nothing.
#
#   ./warm.sh test      100 slides, here, to see how fast this server is
#   ./warm.sh start     all of them, in the background; you can log out
#   ./warm.sh status    how far it is
#   ./warm.sh stop      stop; `start` goes on from there
#   ./warm.sh run       the same as `start`, but stay in front (for Slurm)
#
# Settings, as environment variables:
#
#   WARM_DIR=DIR    where the files go (default: packs, beside this script)
#   SLIDES=N        slides made at once (default: a third of the cores, 2-8)
#   PART=1/4        only the first of four parts, so several machines that
#                   share WARM_DIR can each take one
#   MIN_FREE_GB=N   stop when the disk has less than this left (default 10)
set -u -o pipefail
export LC_ALL=C

here=$(cd "$(dirname "$0")" && pwd)
dir=${WARM_DIR:-$here/packs}
part=${PART:-1/1}
min_free=${MIN_FREE_GB:-10}
cores=$(nproc 2>/dev/null || echo 4)
auto=$((cores / 3)); ((auto < 2)) && auto=2; ((auto > 8)) && auto=8
slides=${SLIDES:-$auto}
batch=${BATCH:-400}
retry_wait=${RETRY_WAIT:-300}

die() { echo "$*" >&2; exit 1; }
[[ $part =~ ^([1-9][0-9]*)/([1-9][0-9]*)$ ]] && ((BASH_REMATCH[1] <= BASH_REMATCH[2])) || die "PART is like 1/4"
nth=${BASH_REMATCH[1]} of=${BASH_REMATCH[2]}
[[ $slides =~ ^[1-9][0-9]*$ ]] || die "SLIDES is a number"
mkdir -p "$dir/overview" "$dir/log" || die "cannot write to $dir"
dir=$(cd "$dir" && pwd)
tag=$nth-of-$of
pidfile=$dir/log/$tag.pid
log=$dir/log/$tag.log
failed=$dir/log/$tag.failed.tsv
blank=$dir/log/$tag.blank.tsv

say() { echo "$(date '+%Y-%m-%d %H:%M:%S') $*"; }
free_gb() { df -Pk "$dir" 2>/dev/null | awk 'NR == 2 { print int($4 / 1e6); ok = 1 } END { if (!ok) print 99999 }'; }
have() { find "$dir/overview" -name '*.pack' | sed 's|.*/||; s|\.pack$||'; }
# This part's slides not made yet and not in the file $1: version, id, address.
todo() {
  awk -F'\t' -v n="$nth" -v of="$of" '
    FILENAME != ARGV[ARGC - 1] { skip[$1]; next }
    FNR % of == n % of && !($2 in skip)' <(have) "$1" "$here/slides.tsv"
}
# The pid of this part's run, if it runs on this machine.
running() {
  local host pid
  [[ -f $pidfile ]] && read -r host pid <"$pidfile" || return 1
  [[ $host == "$(hostname)" ]] && kill -0 "$pid" 2>/dev/null && echo "$pid"
}

# Make the slides of the list $1 (all of one version, $2); its reports go to
# the file $3.
make() {
  mkdir -p "$dir/overview/$2"
  # Nothing is kept from the downloads, and nothing is written in $HOME.
  PATINA_STREAM_CACHE=off PATINA_CONFIG_DIR="$dir/log/config" RUST_LOG=off \
    nice -n 10 "$here/patina-server" pack-tiles --out "$dir/overview/$2" --slides "$slides" \
    <"$1" >"$3" 2>>"$log.errors" &
  child=$!
  wait "$child"
  local code=$?
  child=
  return "$code"
}

run() {
  local limit=${1:-0} other
  other=$(running) && die "already running here (process $other)"
  [[ -x $here/patina-server ]] || die "patina-server is not beside this script"
  if [[ -f $pidfile ]]; then
    say "an earlier run ($(cat "$pidfile")) did not end by itself; going on from it"
  fi
  echo "$(hostname) $$" >"$pidfile"
  child=
  work=$(mktemp -d) || die "no temporary folder"
  trap 'rm -rf "$work" "$pidfile"' EXIT
  trap '[[ -n $child ]] && kill "$child" 2>/dev/null; say "stopped; start again to go on"; exit 143' INT TERM HUP

  local tried=$work/tried start=$SECONDS made=0 bad=0 waits=0 round=1 last=0
  : >"$tried"
  while :; do
    if (($(free_gb) < min_free)); then
      say "stopped: less than $min_free GB of disk left in $dir"
      exit 1
    fi
    todo "$tried" >"$work/todo"
    local left; left=$(wc -l <"$work/todo")
    if ((left == 0 || (limit > 0 && made + bad >= limit))); then
      # The ones that failed get two more goes: most were the network.
      ((limit == 0 && round < 3)) && [[ -s $tried ]] || break
      round=$((round + 1))
      : >"$tried"
      say "trying again what failed"
      continue
    fi
    local take=$batch
    ((limit > 0 && limit - made - bad < take)) && take=$((limit - made - bad))
    local version; version=$(head -n 1 "$work/todo" | cut -f 1)
    awk -F'\t' -v v="$version" -v n="$take" '$1 == v && c++ < n' "$work/todo" >"$work/batch"
    cut -f 3 "$work/batch" >"$work/list"
    make "$work/list" "$version" "$work/reports"
    local code=$? ok err size
    size=$(wc -l <"$work/list")
    err=$(grep -c '"error":' "$work/reports")
    ok=$(($(wc -l <"$work/reports") - err))
    if ((ok == 0 && code != 0 && err == 0)); then
      tail -n 3 "$log.errors" >&2
      die "patina-server does not run here (code $code)"
    fi
    if ((ok == 0 && size >= 5)); then
      # Not the slides: the network, or the disk.
      waits=$((waits + 1))
      say "nothing worked: $(head -n 1 "$work/reports" | sed 's/.*"error":"//; s/"}$//' | cut -c 1-300)"
      ((limit > 0)) && exit 1
      ((waits > 288)) && { say "stopped: nothing worked for a day"; exit 1; }
      say "trying again in $retry_wait seconds"
      sleep "$retry_wait" & child=$!; wait "$child"; child=
      continue
    fi
    waits=0
    cut -f 2 "$work/batch" >>"$tried"
    grep '"error":' "$work/reports" | sed 's/.*"uri":"\([^"]*\)".*"error":"\(.*\)"}$/\1\t\2/' >>"$failed"
    grep '"damaged":' "$work/reports" | sed 's/.*"uri":"\([^"]*\)".*/\1/' >>"$blank"
    made=$((made + ok)) bad=$((bad + err)) last=$((SECONDS - start))
    left=$((left - size))
    say "$made made, $err of the last $size failed, $left left in this round, about $(awk -v s="$last" -v d="$((made + bad))" -v l="$left" 'BEGIN { printf "%.1f", s / d * l / 3600 }') h, $(free_gb) GB of disk free"
  done
  if ((limit > 0 && made > 0)); then
    awk -v s="$((SECONDS - start))" -v n="$made" -v all="$(wc -l <"$here/slides.tsv")" -v kb="$(du -sk "$dir/overview" | cut -f 1)" -v got="$(have | wc -l)" 'BEGIN {
      printf "%d slides took %d s. All %d would take about %.0f hours and %.0f GB here.\n", n, s, all, s / n * all / 3600, kb / got * all / 1e6 }'
    [[ -s $failed ]] && echo "$bad failed, see $failed"
    return 0
  fi
  say "finished: $made slides made in $((last / 60)) min $((last % 60)) s, $(todo /dev/null | wc -l) not made (see $failed), $(sort -u "$blank" 2>/dev/null | wc -l) with a blank tile (see $blank)"
}

case ${1:-} in
  test) run "${2:-100}" ;;
  # Not `run | tee`: that would run it in a process `stop` does not know.
  run) exec > >(tee -a "$log") 2>&1; run ;;
  start)
    pid=$(running) && die "already running (process $pid)"
    nohup "$0" run >/dev/null 2>>"$log" </dev/null &
    sleep 2
    running >/dev/null || { tail -n 3 "$log" >&2; die "it did not start"; }
    echo "started; you can log out. See ./warm.sh status"
    ;;
  stop)
    pid=$(running) || die "not running on this machine$([[ -f $pidfile ]] && echo "; last started on $(cat "$pidfile")")"
    kill "$pid"
    for _ in $(seq 50); do kill -0 "$pid" 2>/dev/null || { echo stopped; exit; }; sleep 0.2; done
    die "still stopping (process $pid)"
    ;;
  status)
    if pid=$(running); then echo "running (process $pid)"; else echo "not running on this machine"; fi
    echo "$(have | wc -l) of $(wc -l <"$here/slides.tsv") slides made, $(du -sh "$dir/overview" | cut -f 1) in $dir"
    [[ -f $log ]] && tail -n 3 "$log"
    exit 0
    ;;
  *) sed -n '2,/^set /{/^set /d;s/^# \{0,1\}//;p;}' "$0"; exit 2 ;;
esac
