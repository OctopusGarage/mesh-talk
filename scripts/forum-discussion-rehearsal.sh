#!/usr/bin/env bash
# Run with the normal test KDF and production quotas. The optional macOS
# volume test fills a fresh 48 MiB disk image, never the developer's drive.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
mode=${1:-scale}
if (( $# )); then shift; fi
build_args=("$@")
unset MESH_TALK_FORUM_FULL_VOLUME
test_core() {
    local evidence=$1
    shift
    CARGO_TERM_COLOR=never cargo test --locked -p mesh-talk-core --lib \
        ${build_args[@]+"${build_args[@]}"} "$@" |
        awk -v evidence="$evidence" '
            BEGIN { count=split(evidence, markers, /[|]/) }
            {
                print; fflush()
                for (i=1; i<=count; i++)
                    if (index($0, markers[i])) observed[i]=1
            }
            /^test result: ok\. [0-9]+ passed; 0 failed;/ { ok=($4 == count) }
            END {
                for (i=1; i<=count; i++) {
                    if (observed[i]) continue
                    print "Missing forum measurement: " markers[i] > "/dev/stderr"
                    ok=0
                }
                exit !ok
            }'
}

case "$mode" in
    relay)
        # Compile once and isolate the timings. Only these named workloads
        # may opt into ignored tests, including on a machine without a LAN.
        carrier=node::forum::tests::discussions::exchange::carrier::selective
        test_core "phase=positions |phase=idle |phase=stale |phase=recovered " \
            -- --include-ignored --exact --nocapture --test-threads=1 \
            node::forum_catalog::tests::selective_scan_churn_evicts_without_growing_or_losing_recent_progress \
            "${carrier}::selective_queue_rotates_matches_and_finishes_without_restarting_completed_pages" \
            "${carrier}::capacity::selective_relay_capacity" \
            node::forum_store::discussion::tests::exchange::limits::scale::relay::selective_encrypted_capacity
        ;;
    scale)
        MESH_TALK_FORUM_ACCOUNTS=100000 test_core "phase=admission posts=64 attempted=100000 " encrypted_forum_scale -- --ignored --nocapture
        test_core "phase=idle " quiet_discussion_progresses -- --nocapture
        test_core "phase=disk_full isolated_volume=false " sqlite_full_withholds_receipt -- --nocapture
        ;;
    disk-full)
        [[ $(uname -s) == Darwin ]] || { echo "disk-full requires macOS" >&2; exit 1; }
        mkdir -p tmp
        scratch=$(mktemp -d "$PWD/tmp/forum-volume.XXXXXXXX")
        mount="$scratch/mount"
        image="$scratch/pressure.dmg"
        cleanup() {
            if [[ -d "$mount" && $(stat -f %d "$mount") != "$(stat -f %d "$scratch")" ]]; then
                hdiutil detach "$mount" || { echo "Retained test mount $mount and $image" >&2; exit 1; }
            fi
            if [[ -d "$mount" ]]; then rmdir "$mount"; fi
            rm -f "$image"
            rmdir "$scratch"
        }
        mkdir "$mount"
        trap cleanup EXIT
        hdiutil create -size 48m -type UDIF -fs HFS+ -volname "Forum test" "$image"
        hdiutil attach "$image" -nobrowse -noautoopen -mountpoint "$mount"
        [[ $(stat -f %d "$mount") != "$(stat -f %d "$scratch")" ]]
        touch "$mount/.forum-test-volume"
        MESH_TALK_FORUM_FULL_VOLUME="$mount" test_core "phase=disk_full isolated_volume=true " sqlite_full_withholds_receipt -- --nocapture
        ;;
    *) echo "usage: $0 [scale|relay|disk-full] [cargo build options]" >&2; exit 2 ;;
esac
