#!/usr/bin/env bash
# Where a test program was when it crashed without a panic (SIGSEGV), on a
# CI machine (#1003).
#
#   scripts/crash-report.sh keep   before the tests: crashes leave a core file
#   scripts/crash-report.sh show   after them: what every thread was doing
#
# The shell that runs the tests must say `ulimit -c unlimited` too.
set -euo pipefail
dir=/tmp/patina-cores
case "${1:-}" in
keep)
    mkdir -p "$dir"
    # %E: the program's path, with ! for /.
    sudo sysctl -qw "kernel.core_pattern=$dir/%E" || echo "crashes leave no core file here"
    ;;
show)
    shopt -s nullglob
    cores=("$dir"/*)
    [ ${#cores[@]} -gt 0 ] || { echo "nothing crashed"; exit 0; }
    command -v gdb >/dev/null || sudo apt-get install -y -qq gdb >/dev/null
    for core in "${cores[@]}"; do
        name=${core##*/}
        program=${name//!//}
        echo "== $program"
        # The thread that crashed comes first.
        gdb -batch -nx -ex "bt 60" -ex "echo \n== every thread\n" -ex "thread apply all bt 25" "$program" "$core" 2>&1 | grep -v '^\[New LWP' | cut -c1-300
    done
    ;;
*)
    echo "usage: $0 keep|show" >&2
    exit 2
    ;;
esac
