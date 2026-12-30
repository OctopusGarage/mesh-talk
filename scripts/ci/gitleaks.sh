#!/usr/bin/env bash
# Pinned prebuilt scanner for the Linux x64 CI job. No source-build fallback.
set -euo pipefail
umask 077

scan_history() {
    local scanner="$1"
    "$scanner" git . --config .gitleaks.toml --redact -v --log-opts="--full-history HEAD"
    # The default path exclusions include package-lock.json. Feed the actual
    # patches without a file identity so those exclusions cannot skip them.
    git log --full-history --diff-merges=first-parent --no-ext-diff --no-textconv --no-renames --text \
        --format= -p HEAD -- ':(glob)**/package-lock.json' ':(glob)**/Cargo.lock' |
        "$scanner" stdin --config .gitleaks.toml --redact
}

if [[ "${1:-}" == "--local" ]]; then
    scan_history gitleaks
    exit 0
fi

readonly version='8.30.1'
readonly digest='551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb'
readonly asset="gitleaks_${version}_linux_x64.tar.gz"
stage="$(mktemp -d "${TMPDIR:-/tmp}/mesh-gitleaks.XXXXXX")"
cleanup() {
    local status=$?
    trap - EXIT
    if ! rm -rf -- "$stage"; then
        printf '%s\n' 'Failed to remove owned Gitleaks staging' >&2
        if [[ "$status" == 0 ]]; then status=1; fi
    fi
    exit "$status"
}
trap cleanup EXIT

downloaded=false
for attempt in 1 2; do
    # A failed transfer may leave partial bytes. Never reuse them on retry.
    rm -f -- "$stage/$asset"
    if timeout --foreground --kill-after=5s 120s \
        gh release download "v${version}" --repo gitleaks/gitleaks \
        --pattern "$asset" --dir "$stage" --clobber; then
        downloaded=true
        break
    fi
    printf 'Gitleaks download attempt %s failed\n' "$attempt" >&2
done
if [[ "$downloaded" != true ]]; then exit 1; fi

archive="$stage/$asset"
if [[ ! -f "$archive" || -L "$archive" ]]; then
    printf '%s\n' 'Expected a regular Gitleaks archive' >&2
    exit 1
fi
# Integrity failure is terminal: never retry or extract different bytes.
printf '%s  %s\n' "$digest" "$archive" | sha256sum -c -
tar -xzf "$archive" -C "$stage" -- gitleaks
scanner="$stage/gitleaks"
if [[ ! -f "$scanner" || -L "$scanner" || ! -x "$scanner" ]]; then
    printf '%s\n' 'Expected a regular executable Gitleaks binary' >&2
    exit 1
fi
reported_version="$("$scanner" version)"
if [[ "$reported_version" != "$version" ]]; then
    printf '%s\n' 'Unexpected Gitleaks version' >&2
    exit 1
fi
# Probe each formerly excluded category separately. One detected file
# must not hide a missed detection in another.
config_path="$PWD/.gitleaks.toml"
# A public, reproducible sample keeps entropy-based detection stable across paths.
value="$(printf '%s' 'mesh-talk scanner positive control' | sha256sum | cut -c1-48)"
for path in \
    crates/mesh-talk-core/src/node/call/member_media.rs \
    src-tauri/src/commands.rs src-tauri/src/google_drive/oauth_tests.rs \
    docs/network-design-reference.md docs/development/testing-guidelines.md Cargo.lock; do
    probe="$stage/control/$path"
    mkdir -p "$(dirname "$probe")"
    printf 'password = "%s"\n' "$value" > "$probe"
    control_status=0
    (cd "$stage/control" && "$scanner" dir . --config "$config_path" --redact --exit-code 42) || control_status=$?
    if [[ "$control_status" != 42 ]]; then
        printf 'Scanner positive control failed for %s (status %s)\n' "$path" "$control_status" >&2
        exit 1
    fi
    rm -f "$probe"
done
scan_history "$scanner"
