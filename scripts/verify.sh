#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

usage() {
    cat <<'HELP'
Usage: scripts/verify.sh [check|smoke|test|case|unit|integration|doc|nextest] [test arguments]
  (no arguments)  Run check and smoke, as in CI
  check           Formatting, Clippy, all Rust tests including docs, package and public checks
  smoke           Build, stage, pack and run the host distribution in an isolated home
  test            Run cargo test, e.g. test --test migration_test invalid_skill_metadata
  case TARGET NAME  Require one passing test by exact name (TARGET is lib or an integration target)
  unit            Run library and binary unit tests
  integration     Run all integration test targets discovered by Cargo
  doc             Run documentation tests
  nextest         Run cargo-nextest if installed (does not include documentation tests)
HELP
}

run() {
    printf '\n==> %s\n' "$*"
    "$@" || {
        local status=$?
        printf 'Verification failed (exit %d) in %s\n' "$status" "$*" >&2
        return "$status"
    }
}

rust_tests() {
    # Fixture processes replace HOME. Resolve mise's Python shim before that happens.
    if [[ "$(command -v python3 || true)" == */mise/shims/python3 ]]; then
        run mise exec -- cargo "$@"
    else
        run cargo "$@"
    fi
}

single_case() {
    if (( $# != 2 )) || [[ ! $1 =~ ^[[:alnum:]_-]+$ || -z $2 || $2 == -* ]]; then
        usage >&2
        return 2
    fi
    local selection=(--test "$1")
    if [[ $1 == lib ]]; then selection=(--lib); fi
    # Cargo returns success for an empty or ignored selection. Check the libtest
    # summary too, preserving Cargo's own exit code for a failing test or build.
    local output status=0
    output=$(rust_tests test --locked "${selection[@]}" -- --exact --color never "$2") || status=$?
    printf '%s\n' "$output"
    if (( status )); then return "$status"; fi
    if [[ ${output##*$'\n'} != 'test result: ok. 1 passed;'* ]]; then
        printf 'Expected one passing test in %s named %s\n' "$1" "$2" >&2
        return 1
    fi
}

check() {
    run cargo fmt --all --check
    run cargo clippy --all-targets --locked -- -D warnings
    rust_tests test --locked
    run node scripts/check-package.mjs --source
    run bash scripts/check-public-safe.sh
}

smoke() {
    run scripts/dev.sh prepare-native
    run node scripts/package-smoke.mjs
}

mode=${1-full}
if (( $# )); then shift; fi
case "$mode" in
    test)        rust_tests test --locked "$@" ;;
    case)        single_case "$@" ;;
    unit)        rust_tests test --locked --lib --bins "$@" ;;
    integration) rust_tests test --locked --test '*' "$@" ;;
    doc)         rust_tests test --locked --doc "$@" ;;
    nextest)     rust_tests nextest run --locked "$@" ;;
    *)
        if (( $# )); then usage >&2; exit 2; fi
        case "$mode" in
            full) check; smoke ;;
            check) check ;;
            smoke) smoke ;;
            -h|--help) usage; exit 0 ;;
            *) usage >&2; exit 2 ;;
        esac
        ;;
esac
printf '\nVerification passed (%s, %ds)\n' "$mode" "$SECONDS"
