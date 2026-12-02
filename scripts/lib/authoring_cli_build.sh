#!/usr/bin/env bash

genesis_build_authoring_cli() {
  local -a GENESIS_AUTHORING_CARGO_ARGS
  genesis_configure_authoring_cargo_args dev
  cargo build -p gc_cli --bin genesis "${GENESIS_AUTHORING_CARGO_ARGS[@]}" "$@"
}

genesis_configure_cli_diagnostics_cargo_args() {
  # Enable the same production and parity features for the producer and checker.
  genesis_configure_authoring_cargo_args test
  GENESIS_AUTHORING_CARGO_ARGS+=(-p gc_cli -p gc_cli_driver --features gc_cli/parity-harness)
}

genesis_configure_authoring_cargo_args() {
  local profile="$1"
  # Retain cold starts and optimize only bootstrap computation.
  GENESIS_AUTHORING_CARGO_ARGS=(
    --config "profile.$profile.package.gc_coreform.opt-level=1"
    --config "profile.$profile.package.gc_kernel.opt-level=1"
    --config "profile.$profile.package.gc_prelude.opt-level=1"
  )
}
