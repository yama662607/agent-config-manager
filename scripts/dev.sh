#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

usage() {
    echo 'Usage: scripts/dev.sh run [acm arguments] | setup | fmt | build | prepare-native | clean | upgrade'
}

mode=${1--h}
if (( $# )); then shift; fi
if [[ "$mode" == run ]]; then exec cargo run --locked --bin acm -- "$@"; fi
if (( $# )); then usage >&2; exit 2; fi

case "$mode" in
    setup) cargo fetch --locked ;;
    fmt) cargo fmt --all ;;
    build) node scripts/build-native.mjs ;;
    prepare-native)
        node scripts/build-native.mjs
        node scripts/prepare-native.mjs
        ;;
    clean) cargo clean ;;
    upgrade)
        changes=$(git status --porcelain)
        if [[ -n "$changes" ]]; then
            echo 'Dependency upgrades require a clean working tree.' >&2
            exit 1
        fi
        cargo update
        scripts/verify.sh
        ;;
    -h|--help) usage ;;
    *) usage >&2; exit 2 ;;
esac
