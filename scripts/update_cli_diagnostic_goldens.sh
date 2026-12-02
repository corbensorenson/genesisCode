#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

source scripts/lib/cargo_target_dir.sh
source scripts/lib/authoring_cli_build.sh
genesis_configure_cargo_target_dir \
  "$ROOT_DIR" \
  "cli-diagnostic-goldens" \
  "root-host"

genesis_configure_cli_diagnostics_cargo_args
GENESIS_UPDATE_DIAGNOSTIC_GOLDENS=1 \
  cargo test "${GENESIS_AUTHORING_CARGO_ARGS[@]}" --test cli_diagnostic_goldens \
    diagnostic_failure_envelopes_match_versioned_goldens -- --exact

python3 scripts/lib/gc_diagnostic_goldens.py --check
