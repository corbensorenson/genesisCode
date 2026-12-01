> Bundle Entry: `docs/spec/GCPM_BUNDLE_v0.1.md`
> Legacy Split Doc: Prefer the bundle entrypoint for agent retrieval; this file retains detailed, topic-local semantics.

# GCPM Workflow Reports v0.1

Deterministic AI-facing workflow summaries are emitted in `--json` under `data.report` for:

- `gcpm add` -> `genesis/pkg-add-report-v0.1`
- `gcpm remove` -> `genesis/pkg-remove-report-v0.1`
- `gcpm lock` -> `genesis/pkg-lock-report-v0.1`
- `gcpm update` -> `genesis/pkg-update-report-v0.1`
- `gcpm run` -> `genesis/pkg-run-report-v0.1`
- `gcpm build` -> `genesis/pkg-build-report-v0.1`
- `gcpm install` -> `genesis/pkg-install-report-v0.1`
- `gcpm verify` -> `genesis/pkg-verify-report-v0.1`
- `gcpm doctor` -> `genesis/pkg-doctor-ai-report-v0.1`
- `gcpm env` -> `genesis/pkg-env-report-v0.1`
- `gcpm publish` -> `genesis/pkg-publish-report-v0.1`
- `gcpm bridge` -> `genesis/pkg-bridge-report-v0.1`
- `gcpm self-optimize` -> `genesis/pkg-self-optimize-report-v0.1`

## Purpose

These reports provide machine-actionable:

- what changed
- why it changed
- deterministic next-step options

## Shared Fields

All report objects include:

- `schema`
- `workflow`
- `changed`
- `why`
- `fix_options` (vector of deterministic options with `id`, `command`, `why`)

## Lock Report

- `lock`
- `lock_hash`
- `locked_count`
- `rationale_count`
- `rationale_artifact`
- `strict`

## Update Report

- `lock`
- `lock_hash`
- `updated_count`
- `selected_count`
- `rationale_count`
- `rationale_artifact`

## Publish Report

- `remote`
- `ref`
- `policy`
- `depth`
- `requested_commit`
- `published_commit`
- `expected_old`

Reports are emitted even when publish fails, so AI agents can continue with deterministic remediation planning.

## Bridge Report

- `ecosystem`
- `name`
- `version`
- `source`
- `source_hash`
- `commit`
- `snapshot`
- `provenance_root`
- `conversion_evidence`
- `attestation`
- `lock`
- `dep_name`
- `registry`

## Operational Expansion

The report surface now covers dependency mutation (`add/remove`), execution/build (`run/build`), environment realization (`env`), and verification/remediation loops (`install/verify/doctor`). This keeps agents on deterministic command-level remediation paths instead of prompt-level heuristics.


## Self-Optimization Preview Evidence

For a changed `gcpm self-optimize --dry-run` proposal, `data.report.preview_store`
locates the private content-addressed store and `data.report.report_artifact`
names its CoreForm report. Its optional `:original-snapshot-artifact`,
`:candidate-snapshot-artifact`, and `:execution-profile-artifact` refer to JSON
objects in the same store. Read each object by its BLAKE3 content address. The
same report binds those objects to the proposed module pairs, the disposition,
and the translation and package-obligation results when available.

The two `genesis/package-preview-snapshot-v0.1` objects contain the root manifest
path, the workspace snapshot identity, and the sorted inventory. Each inventory
entry supplies a relative path, byte length, workspace blob identity and raw
content address. Shared content is retained once. The original and candidate
include transitive local dependencies. A pack operation may repin manifests.
Other dependency or policy content remains identical.

The `genesis/package-preview-profile-v0.1` object records the evaluator version,
backend, frontend selection, requested step and memory ceilings, and pure
observation mode. The manifests retain package ceilings. When selected, the
self-host artifact and capability override resolve by content address. The Rust
parity frontend is a development observation. A preview with no proposed
rewrites leaves the evidence store empty.


## Self-Optimization Apply

A live invocation builds and validates the same proposal in private before it
starts apply. The package snapshot must still match the captured original
after the workspace lock has been acquired. Before replacing files, apply stores
the verified snapshots and the report that approved their pair. A successful
report sets `:promoted true` and links to that pre-apply report through
`:approval-artifact`. The returned `preview_store` field locates the evidence
for either invocation mode.

The workspace journal and process-owned lock live under
`.genesis/agent-sessions/`. A prepared journal records the original and candidate
snapshot identities and the approval. A restart takes the same lock and restores
the original bytes for an interrupted prepared apply. Recovery inspects the
entire write set first. A file that matches neither recorded version causes
`session/apply-conflict` and leaves the journal available for inspection.
Independent edits outside the write set are preserved. A committed journal
finishes its session state transition, where applicable. The lock file contains
an ownership marker and remains after the process releases its lock. Hosts
without a process-owned lock return `session/apply-unsupported` for live apply.
