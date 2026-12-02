# Effect Log (`.gclog`) v0.2

This document is **normative** for the on-disk effect log format used by `genesis run` and `genesis replay`.

## Encoding

- A `.gclog` file is a single canonical CoreForm term (a map) optionally followed by trailing whitespace/newline.
- All hashes inside the log are 32-byte BLAKE3 digests stored as `Bytes` (length 32).

## Header Schema

Top-level keys:

- `:version` (int): the current writer emits `5`. The parser also reads the version 2, 3, and 4 headers.
- `:value-hash-profile` (string): version 5 requires `"genesis/runtime-value-hash/v0.4"`. Version 4 requires `"genesis/runtime-value-hash/v0.3"`. Versions 2 and 3 reject this field.
- `:program-hash` (bytes32): the canonical module digest for `genesis run`. Runtime-generated package-test and task logs bind the evaluated effect program with the selected runtime-value profile because their executable value includes resolved bindings and arguments.
- `:toolchain` (string): toolchain identifier (e.g. `genesis 0.2.0`).
- `:entries` (vector): ordered list of entries.

## Entry Schema

Each entry is a map with keys:

- `:i` (int): 0-based effect index.
- `:op` (symbol): fully-qualified op symbol.
- `:payload-h` (bytes32): the payload digest under the version's term hash profile.
- `:cont-h` (bytes32): the continuation digest under the version's runtime-value hash profile.
- `:req-h` (bytes32): request hash (see `docs/spec/VALUE_EFFECT_HASH.md`).
- `:task-id` (string, optional): deterministic task id for task lifecycle events.
- `:parent-task` (string, optional): deterministic parent task id.
- `:schedule-step` (int, optional): deterministic global schedule counter for task lifecycle events.
- `:await-edge` (string, optional): deterministic awaited task id for `core/task::await`.
- `:decision` (symbol): `:allow` or `:deny`.
- `:cap` (term): stable policy descriptor (may be `nil` on deny).
- `:resp` (map): response descriptor (inline or artifact reference).
- `:resp-h` (bytes32): the reconstructed response digest under the version's runtime-value hash profile.

Notes:
- `:version` is mandatory. Missing or unknown versions fail before entry interpretation. Replay selects the matching evaluation profile before constructing the program value. Inspect version 2 logs in the current reader and replay them with their authenticated original toolchain.
- [Value and effect hashing](VALUE_EFFECT_HASH.md) defines the version 5 live-cell graph digests, version 4 active-path digests, and version 3 legacy digests. All three retain canonical program and artifact identities.
- `:cap` is intended for stable, non-secret configuration metadata. The v0.2 toolchain does not record filesystem paths (such as `base_dir`) in logs to avoid nondeterminism and path leakage.
- Production replay submits all logged facts and canonical runtime observations to the artifact-loaded `core/effects::replay-authority` defined by `SELFHOST_REPLAY_AUTHORITY_v0.1.md`. That GenesisCode authority validates request/response hashes and deterministic scheduler metadata and enforces `:decision`/`:cap` structural consistency (`allow` => cap map with `:op`, `deny` => `nil` cap). The legacy Rust checker is parity-harness-only and is not a production fallback.

## Response Schema (`:resp`)

Response is a map:

- `:kind` (symbol): one of:
  - `:ok` / `:error`: inline response stored in `:value`
  - `:ok-artifact` / `:error-artifact`: response stored as a CoreForm term artifact (UTF-8 CoreForm bytes)
  - `:ok-bytes-artifact` / `:error-bytes-artifact`: response stored as raw bytes artifact (reconstructed as `Bytes`)
- `:value` (term): present for `:ok` and `:error`
- `:artifact` (string): present for `*-artifact` kinds, content-addressed artifact hash (lowercase hex BLAKE3)

Artifact lookup is performed in the configured artifact store directory (see `docs/spec/CAPS_TOML.md` and `docs/spec/EVIDENCE_STORE.md`).

## Offline migration

`genesis replay program.gc --log archived.gclog --migrate-to current.gclog`
verifies a version 3 or 4 log using the self-hosted replay authority and
the log's original evaluation profile. The current evaluator receives only the
recorded responses whose source replay steps have passed verification. The
two evaluations must request the same exact operations and payload terms and
return identical plain CoreForm data. Both use the same program and response
artifacts. Supply `--store` when the source log references a response store.

Migration writes a complete version 5 log at a new destination. An existing
destination is preserved. Failed verification produces no new log. Keep the
archive, program, and response store. The migrated log retains the original
toolchain field. Replay the migrated log with the same
program and response store. Version 2 logs use the authenticated original
reader described in [Version Surfaces](VERSION_SURFACES_v0.1.md).
