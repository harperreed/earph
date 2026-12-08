# ABOUTME: Run a Linux qualification replay in a private work directory.
# ABOUTME: Stop its process group and remove generated files when the replay exits.
run_replay() {
    local output=$1 operation=$2 release=${3:-}
    local work child= status=0
    case ${EARPH_KEEP_REPLAY_ARTIFACTS:-0} in
        0|1) ;;
        *) echo "EARPH_KEEP_REPLAY_ARTIFACTS must be 0 or 1" >&2; return 2 ;;
    esac
    mkdir -m 700 -- "$output"
    work=$output
    # This function owns the remainder of the launcher and exits with its child's status.
    finish_replay() {
        local result=$? attempt
        trap - EXIT
        trap '' HUP INT TERM
        if [[ -n $child ]] && kill -TERM -- "-$child" 2>/dev/null; then
            for ((attempt=0; attempt<20; attempt++)); do
                kill -0 -- "-$child" 2>/dev/null || break
                sleep .05
            done
            kill -KILL -- "-$child" 2>/dev/null || true
            wait "$child" 2>/dev/null || true
        fi
        if [[ -n $release ]]; then
            "$release" || result=1
        fi
        if [[ -n $work && $work != "$output" ]]; then
            rm -rf -- "$work" || result=1
        fi
        exit "$result"
    }
    trap finish_replay EXIT
    # Defer a signal between spawning the group and recording its process ID.
    trap 'status=129; [[ -z $child ]] || exit "$status"' HUP
    trap 'status=130; [[ -z $child ]] || exit "$status"' INT
    trap 'status=143; [[ -z $child ]] || exit "$status"' TERM
    if [[ ${EARPH_KEEP_REPLAY_ARTIFACTS:-0} == 0 ]]; then
        work=$(mktemp -d -- "$TMPDIR/replay.XXXXXXXX")
    fi
    # Give the whole trial one group, including pipelines and grandchildren.
    set -m
    [[ $status == 0 ]] || exit "$status"
    (set +m; "$operation" "$work" "$output") &
    child=$!
    [[ $status == 0 ]] || exit "$status"
    wait "$child" || status=$?
    exit "$status"
}
