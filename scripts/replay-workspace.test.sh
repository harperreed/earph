#!/usr/bin/env bash
# ABOUTME: Exercise replay retention and cancellation with a real child process.
# ABOUTME: Run directly on Linux without starting a guest or display.
set -euo pipefail
if ! "$(dirname "$0")/active_test_workspace.py"; then
    exec "$(dirname "$0")/test-workspace" -- bash "$0" "$@"
fi
here=$(dirname "$(realpath "$0")")
if [[ $# == 2 ]]; then
    source "$here/replay-workspace.sh"
    example() {
        printf 'fixture' > "$1/fixture"
        printf 'receipt' > "$2/receipt"
        case $mode in
            failure) return 12 ;;
            orphan)
                sh -c 'trap "" TERM; echo $$ > "$1/pid"; exec sleep 30' sh "$2" &
                while [[ ! -s $2/pid ]]; do sleep .01; done
                return 12 ;;
            stubborn)
                trap '' TERM
                sh -c 'echo $$ > "$1/pid"; exec sleep 30' sh "$2" ;;
        esac
    }
    mode=$1
    run_replay "$2" example
fi
test_root=$(mktemp -d)
trap 'rm -rf -- "$test_root"' EXIT
unset EARPH_KEEP_REPLAY_ARTIFACTS
for mode in success failure; do
    code=0
    bash "$0" "$mode" "$test_root/$mode" || code=$?
    expected=0
    if [[ $mode == failure ]]; then expected=12; fi
    [[ $code == "$expected" && $(ls -A "$test_root/$mode") == receipt ]]
done
EARPH_KEEP_REPLAY_ARTIFACTS=1 bash "$0" success "$test_root/inspect"
[[ -s $test_root/inspect/fixture && -s $test_root/inspect/receipt ]]
if bash "$0" success "$test_root/inspect" 2>/dev/null; then exit 1; fi
[[ -s $test_root/inspect/fixture ]]
live() {
    local state
    [[ -r /proc/$1/stat ]] || return 1
    read -r _ _ state _ < "/proc/$1/stat" || return 1
    [[ $state != Z ]]
}
code=0
bash "$0" orphan "$test_root/orphan" || code=$?
read -r orphan < "$test_root/orphan/pid"
if live "$orphan"; then
    kill -KILL "$orphan"
    echo 'failed trial left its child running' >&2
    exit 1
fi
[[ $code == 12 && $(ls -A "$test_root/orphan") == $'pid\nreceipt' ]]
bash "$0" stubborn "$test_root/cancel" &
launcher=$!
for ((i=0;i<200;i++)); do
    [[ -s $test_root/cancel/pid ]] && break
    sleep .01
done
read -r sleeper < "$test_root/cancel/pid"
kill -TERM "$launcher"
code=0
wait "$launcher" || code=$?
[[ $code == 143 && $(ls -A "$test_root/cancel") == $'pid\nreceipt' ]]
! live "$sleeper"
