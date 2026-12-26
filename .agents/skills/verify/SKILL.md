---
name: verify
description: Verify changes in agent-config-manager before a commit or PR. Select Rust regressions, check isolated CLI and TUI behavior, and exercise native npm packaging with the shared CI scripts.
---

# Verify ACM

Work from the repository root. Start with the user-visible outcome and the files that must stay untouched. Inspect the diff, including new files, and select the smallest check that can disprove the intended result.

## Choose a check

- For a bug, add a failing case first. Run `scripts/verify.sh test --test <target> <filter>` before and after the fix. Check that the intended assertion ran and failed for the expected reason. A filter matching zero tests exits successfully.
- Use `scripts/verify.sh unit` for pure rules, `scripts/verify.sh integration` for all Cargo integration targets, and `scripts/verify.sh doc` for doctests. Use `scripts/verify.sh nextest` when available for isolated runs. Keep the standard Cargo pass to catch process-shared state and run doctests.
- Use `scripts/dev.sh fmt` to format. Run `scripts/verify.sh check` for the source checks. Before committing or submitting a PR run `scripts/verify.sh` for the full CI sequence including the host package smoke test. Run `scripts/verify.sh smoke` to isolate packaging failures.

## Exercise the changed behavior

Use `tests/common/mod.rs` and its `Fixture` for CLI mutations. Use fake provider commands. For desktop plugin discovery, set discovery_roots to a fixture directory. Isolating HOME alone still allows scans of system application directories. Keep HOME, USERPROFILE and ACM_CATALOG_DIR isolated, and clear provider home overrides. In-process tests that change these variables must serialize access and restore them. Use separate processes for incompatible target registries.

| Changed area | Evidence to collect |
| --- | --- |
| CLI or profiles | Check stdout as one JSON document, stderr, exit code, per-target successes and retries. Cover a profile and a built-in pointing at separate homes. Place global flags on different subcommand levels too. For example, verify the effective root of `--project plugin list --catalog` from the fixture home. |
| Catalog or provider writes | Compare the destination, symlinks, comments and unknown fields before and after. Try malformed metadata before replacing an existing payload. Include valid TOML of the wrong type, such as an unquoted date in a path field. Check the effective destination after parsing. Check that reads and dry runs leave no catalog or lock files. |
| Skills or plugins | Compare the preview to the resulting files. Exercise local edits, incomplete activation, unknown provider state and a repeat operation where relevant. |
| TUI | Exercise key or mouse input using a test terminal. Assert rendered state and the resulting files, including cancellation or partial failure. |
| Distribution or scripts | Check the staged executable, package contents and launcher failure status. Exercise an invalid invocation and confirm a nonzero exit propagates. For ignore changes, check both root and nested settings with `git check-ignore --no-index`. |

## Keep the checks useful

Report commands, test counts, observed behavior and limitations. For a missed regression, identify why it passed. Put repeatable checks in a Rust test or under `scripts/`. Update this skill when the choice of check or the interpretation of evidence changes. Re-run the improved check against a known failing case. Remove obsolete advice as the coverage evolves.
