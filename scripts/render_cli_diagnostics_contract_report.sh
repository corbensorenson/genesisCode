#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

if [[ "$#" -ne 3 ]]; then
  echo "usage: $0 <report-output> <history-output> <history-input>" >&2
  exit 2
fi

REPORT_PATH="$1"
HISTORY_PATH="$2"
HISTORY_INPUT_PATH="$3"

source "$ROOT_DIR/scripts/lib/cargo_target_dir.sh"
source "$ROOT_DIR/scripts/lib/authoring_cli_build.sh"
source "$ROOT_DIR/scripts/lib/profile_gate_timing.sh"
genesis_configure_cargo_target_dir \
  "$ROOT_DIR" \
  "check-cli-diagnostics-contract" \
  root-host

START_MS="$(genesis_profile_gate_now_ms)"
BUDGET_MS="${GENESIS_CLI_DIAGNOSTICS_CONTRACT_BUDGET_MS:-300000}"

# Resolve the required parity fixture dependencies once. The normal genesis binary
# still links the production driver; genesis_parity uses the separate parity driver.
# Without this feature cli_structured_failures silently contains zero tests. Include
# the normal driver's complete library suite instead of rebuilding its dependencies
# after switching back from parity fixtures merely to select eleven unit tests.
genesis_configure_cli_diagnostics_cargo_args
cargo test "${GENESIS_AUTHORING_CARGO_ARGS[@]}" \
  --lib \
  --test cli_diagnostics_matrix \
  --test cli_human_diagnostics \
  --test cli_structured_failures \
  --test cli_diagnostic_goldens \
  --quiet

BASELINE_HISTORY=""
if [[ "$HISTORY_INPUT_PATH" != "$HISTORY_PATH" && -f "$HISTORY_INPUT_PATH" ]]; then
  BASELINE_HISTORY="$HISTORY_INPUT_PATH"
fi

genesis_profile_gate_emit_runtime_report \
  "cli-diagnostics-contract" \
  "genesis/cli-diagnostics-contract-v0.1" \
  "$REPORT_PATH" \
  "$HISTORY_PATH" \
  "$START_MS" \
  "$BUDGET_MS" \
  "1" \
  "" \
  "" \
  "$BASELINE_HISTORY"

echo "cli-diagnostics-contract: ok"
