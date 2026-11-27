# GenesisCode Core repair plan

**Decision.** A compiler or package command may publish a result only when its evidence covers the user's original input, the transformation actually performed, and the exact output being published. A preview must leave the live package closure byte-for-byte intact. Apply the same identity, resource, and recovery discipline to replay, bootstrap caches, registry writes, session apply, and the evidence verifier.

**Baseline, 2026-11-27.** The review used the production CLI built from `8ce19b962fafc165c722da03d43601160d90fe70` plus 14 pending working-tree paths on `codex/correctness-recovery-roadmap`. Four findings below were demonstrated through the CLI. Six came from tracing current code. The hosted results apply to the committed PR head. At plan creation all 14 pending paths matched the saved policy-repair checkpoint. Treat these as three distinct evidence sets.

**Scope and authority.** This is the implementation checklist for the requested review repairs. The work route is `user-task`. [ROADMAP §3.29](ROADMAP.md#329-correctness-recovery-roadmap-2026-10-01), [the active defect ledger](upgrade_plan.md), and the normative contracts govern acceptance. The numbered items below are local references, with no new roadmap task IDs. The goal covers these repairs, the four observed integration failures, and the existing F01–F11 recovery obligations. Program-wide product maturity and the full Core release are separate milestones.

**Readiness after repair.** The self-host ledger records 12 of 36 applicable decisions at H2, with none at H3 or H4. The capability matrix records 29 L1 foundations and 16 unsupported L0 product targets. For each affected Core decision, retain its remaining bootstrap or independent conformance obligation under its existing roadmap owner. Change a support claim only when evidence covers the named target and host. The handoff that enables downstream development remains exact reviewed R9.4.f. [Self-host authority](docs/status/SELFHOST_AUTHORITY_v0.1.md) · [Capability matrix](feature_matrix.md)

## Execution order

1. **Finish the pending retired-policy transaction first.** Establish the current source and artifact identities, reuse matching focused observations, and follow item 11 through generated promotion, complete diff review, and publication of the coherent transaction. Record any other red hosted jobs against their exact revision for items 12–14. Those jobs have their own fixes.
2. **Protect users from incorrect compiler output and package promotion.** First enforce the emission decision in item 2 against the known bad transform so the negative control remains sensitive. Then fix both rewrite paths in items 1–2 and propagate validation budgets in item 5. For packages, build the isolated closure in item 4 before using it to compare the original and candidate in item 3. Keep changes serial and make each intermediate behavior safe.
3. **Complete the shared trust boundaries.** Follow §3.29's prerequisite order for the existing rows, reusing repairs already present. Bind runtime identities and compatibility in item 6, then executable cache provenance in item 7. Apply items 8–10 at their shared library boundaries. Complete session recovery before relying on it for crash-safe package promotion.
4. **Restore and accept integration.** Address items 12–14 when their failing job next constrains the active transaction. Obtain one exact revision carrying all accepted fixes and the evidence listed in the closing checklist. Use `python3 scripts/lib/roadmap_execution_manifest.py --slice` at transaction boundaries. Keep R4.2.e as the selected Core work while it owns the prerequisite. For work governed by a later owner, carry the finding to its dependency-ready slice.

## Production failures to fix

### 1. Preserve conditional semantics during optimization

**Observed.** `(let ((flag false)) (if flag "left" "right"))` evaluated to `"right"`. Default optimization produced `(let ((flag false)) "left")`. The explicit Stage 1 gate caught the mismatch. The structural rule classifies a symbol in expression position as a truthy literal. String branches exercise a different optimizer path from some integer-only cases.

**Repair.** In [the structural optimizer](crates/gc_opt/src/lib.rs), fold a conditional only when evaluating its condition is known to yield that truth value without discarding an observable failure. Distinguish a variable reference from quoted symbol data. Review the corresponding [e-graph rules](crates/gc_opt/src/pure_egg.rs) and self-hosted optimizer where applicable.

**Accept when** production CLI and library regressions agree with reference evaluation for false, nil, true, shadowed and unbound conditions, quoted symbols, and nested branches. Exercise both optimizer paths. Preserve the value or structured failure, including which branch is evaluated. Retain at least one positive fold so disabling optimization wholesale cannot satisfy the check.

### 2. Preserve arithmetic failures and require end-to-end validation before emission

**Observed.** `(prim int/add 0 true)` evaluated to sealed `core/type-error`. Default optimization returned `true`. With `--emit-wasm` the CLI wrote 37 bytes and exited zero while reporting `stage1.ok = false` and `stage2.ok = true`. The explicit Stage 1 gate exited 30.

**Repair.** Audit identity, annihilator, self-comparison, and reordering rules in the e-graph and local folder. Require the operand type and evaluation properties each rule needs, or preserve the expression. In [the shared command pipeline](crates/gc_opt/src/lib.rs), require a successful original-to-transformed check and transformed-to-Wasm check before artifact publication. Validate the actual candidate bytes and associated result tables, then write that same candidate. Define the behavior of ordinary optimized-source output when its computed comparison fails. Preserve diagnostic reporting for failed candidates. Route CLI, package build, and applicable native/WASI callers through the common decision.

**Accept when** wrong-type, unresolved-name, and failed-operand cases preserve their errors. A valid integer identity still optimizes. An injected bad Stage 1 result followed by a successful Stage 2 comparison must leave pre-existing output bytes intact and create no new output. Exercise default options, explicit gates, source-only output, Wasm output, and combined outputs. Verify the digest of the artifact a successful invocation actually writes.

**Local observations for items 1–2, 2026-11-27.** Before changing either rewrite path, the repaired command rejected the original wrong-type transform under source output, combined Wasm/source output, staged evaluation, and a Stage 2 gate. All four returned exit 30 with the Stage 1 diagnostic. After the rewrite repair the production CLI evaluated the original and optimized forms to the same value or structured error in all eight branch and arithmetic cases. The workspace `gcpm run` optimization action preserved the existing Wasm on refusal and emitted the valid 42 fixture. Direct `gcpm build` constructs target bundles from source and package identities through a separate packager. Its edge and service-runtime adapters have their own entrypoint contract. Package proposal promotion remains governed by items 3–4.

**Published optimizer repair, 2026-11-27.** Commit `910117a71e20f6e8329c6926d87e7b92bff7141c` contains the guarded rewrites, shared publication decision, and regenerated toolchain. Its 26 generated-authority checks passed. Four production checks used the promoted artifact through native and WASI workspace discovery. Successful runs checked the actual output digest. Both rejection cases preserved both existing output files. The artifact SHA-256 was `3d7a8d1d5c0319458b444aa9f7798fbe252f66627fa570ff751ee5e288644980`. Track hosted and independent acceptance separately. [Published repair](https://github.com/corbensorenson/genesisCode/commit/910117a71e20f6e8329c6926d87e7b92bff7141c)

**Outstanding publication case.** When `--emit-wasm` and `--out` name the same destination, the candidate reports a validated 37-byte Wasm module and then writes the three source bytes `42\n` over it. Admit both destinations before writing. Exercise identical paths, alternate spellings and filesystem aliases on supported hosts, preserve previous contents on refusal, and verify that a valid distinct pair contains both promised outputs.

### 3. Establish the real baseline for package translation validation

**Observed.** A no-test package promoted the erroneous rewrite in item 2 with a translation record containing `:note "no tests"`. With a real suite, the proposal reported a change from `a514a8dc…` to `f20f09f7…`. The evidence used `f20f09f7…` for both sides and reported `:changed false`.

**Repair.** Change [self-optimization](crates/gc_cli_driver/src/pkg_self_opt.rs) and [the obligation runner](crates/gc_obligations/src/obligation_translation.rs) to consume the two immutable package closures from item 4. Bind each module pair, added or removed module where supported, dependency pins, test inventory, execution profile, and outcomes to the proposal. Run the same applicable observations on each snapshot. Match the evidence to the proposal before promotion. Make the no-test outcome explicit in the promotion contract. A changed package requires an applicable semantic comparison. Audit consumers of the existing report shape and version changes where required. [Translation contract](docs/spec/TRANSLATION_VALIDATION.md)

**Accept when** a real change has the same before/after pair in the proposal and verifier output, an intentionally wrong pair is rejected, and a dropped or mismatched test observation prevents promotion. Cover no tests, a passing but unrelated test, an applicable failing case, a valid rewrite with adequate evidence, and an unchanged package. Verify the promoted closure matches the accepted candidate exactly.

### 4. Isolate package previews and make promotion recoverable

**Observed.** A successful `gcpm self-optimize --dry-run` restored the root manifest and module but rewrote the dependency manifest and inserted a pin. Recursive [packing](crates/gc_obligations/src/obligations/manifest_hashing.rs) writes into every dependency. Root rollback cannot cover those writes.

**Repair.** Capture the complete local package and dependency closure with the existing snapshot machinery. Materialize a private candidate or use a read-only pack interface with explicit candidate outputs. Keep pinning, formatting, and candidate artifacts within that transaction. At apply time recheck the live base under the writer lock, commit only the authorized change set, and recover partial writes using item 9. Treat a concurrent user edit as a stale base.

**Accept when** dry-run, refusal, interruption, and successful promotion are each checked against a full before/after inventory. Include nested and shared dependencies, unpinned manifests with comments, existing evidence, and a concurrent edit. For preview and refusal, compare source and manifest bytes and directory membership. On successful promotion verify the exact approved delta. Run a production CLI test alongside the existing [root-only parity fixture](crates/gc_cli/tests/cli_pkg_self_optimize.rs).

## Shared runtime and storage boundaries

The six findings below came from inspection. For each, first establish the behavior of the current revision with a bounded fixture, existing retained control, or deterministic failure injection. Record an independently reviewable falsification if the premise has ceased to hold.

### 5. Carry evaluation limits through Stage 1 validation

[Stage 1 validation](crates/gc_opt/src/lib.rs) constructs an unlimited evaluation context for each side. Trace `StepLimit` and memory limits from CLI, package, and library entry points. Give original and candidate comparable, explicit budgets under the selected profile. Preserve documented defaults and explicitly authorized unlimited behavior. Distinguish exhaustion from value mismatch in machine-readable results. Accept with small deterministic fixtures below, at, and above the applicable step and memory limits. Exercise both sides and ensure exhaustion prevents artifact publication.

**Confirmed, 2026-11-27.** The published `cf6e17b4` production CLI accepted `--step-limit 1 optimize` on `(prim int/add 20 22)`, reported Stage 1 success and wrote 37 Wasm bytes. The package obligation observer already passes its manifest limits to both evaluations. The CLI, library, browser bridge and trusted artifact builder have distinct call sites to verify.

### 6. Finish runtime value identity and replay migration

[Value hashing](crates/gc_kernel/src/value.rs) and [replay](crates/gc_effects/src/runner_replay_authority.rs) still consume the legacy profile. Inventory every writer, reader, store and continuation consumer. Specify the identity of data, nested keys, closures, named captures, recursive module environments, partial applications, seals, and effect continuations. Build on the [bounded structural term codec](crates/gc_kernel/src/runtime_term_hash.rs). Make cycles, sharing, ordering, resource limits, and tier equivalence explicit. Preserve published store domains. Introduce an explicit value/log profile, compatibility reader, mixed-profile refusal, and a migration path with original logs retained. [Identity contract](docs/spec/VALUE_EFFECT_HASH.md)

Accept with independent golden vectors, both evaluation tiers, equal captures constructed differently, unequal captures with identical bodies, proper/improper pairs, nested containers, cyclic bindings, run/replay, historical logs, and bounded rejection. Check data equality as well as digests so the hash implementation cannot serve as its own oracle. This supplies the runtime part of F01/P1.9.

### 7. Prove compiled bootstrap cache provenance

The [cache reader](crates/gc_prelude/src/selfhost_compiled_cache.rs) checks identifiers and structure. The [loader](crates/gc_prelude/src/selfhost_coreform_v1.rs) can execute cached modules before doing cold-path source verification. Define the trusted input for the expected executable identity, including canonical module forms, compiler/format profile, and ordered module identities. Establish it independently of the cache being read. A checksum stored only alongside cached bytes cannot establish provenance. Where that binding is unavailable, compile the trusted forms. Apply bounded decoding and evaluate candidates in an isolated environment so failed loads discard all partial bindings.

Accept with equivalent cold/warm outcomes, valid legacy-cache recovery, stale compiler/profile, incomplete and structurally valid but unbound entries, and a failed load partway through a module sequence. Compare resulting bindings and semantic outcomes with a clean bootstrap. Inspect both disk and in-memory reuse.

### 8. Serialize file-registry upload updates

In [the file backend](crates/gc_registry/src/registry/file_backend.rs), chunk bytes and the list of received indices have separate writes. Establish a per-session serialization and durability contract shared by chunk, status, and finish. Define same-index retries, conflicting replacements, finish races, bounded assembly, and recovery between chunk and metadata persistence. Keep the final store installation hash-verified. Review filesystem semantics for each supported adapter. [Registry contract](docs/spec/REGISTRY_POLICY.md)

Accept with two coordinated writers to distinct indices, same-index retries, an overlapping finish, and restart at each persistence boundary. Acknowledged chunks must survive until a specified terminal action. A successful finish must install exactly the advertised bytes once. Test the real file adapter in addition to the native HTTP implementation.

### 9. Recover session apply after interrupted ownership

[Session apply](crates/gc_cli_driver/src/agent_session/apply.rs) creates a pathname lock before its cleanup guard exists. Define ownership across process death and retain enough transaction state to distinguish prepared, partially applied, and committed work. Prefer a kernel-released lock where supported. Reconcile a pending journal against the recorded base, candidate, and live identities before admitting another writer. Preserve third-party edits and return a specific recovery conflict when they prevent automatic reconciliation.

Accept with deterministic interruptions after lock acquisition, before recording ownership, during multi-file writes, and before final state publication. Restart with a fresh process. Verify one writer at a time, eventual progress, accurate busy/I/O diagnostics, and either the exact base or exact accepted candidate after recovery. Include a live owner and an unrelated edit as preservation controls.

### 10. Bound standalone verifier input reads on the opened handle

The [standalone verifier](tools/genesis-evidence-verifier/src/verify.rs) checks metadata and then reads the entire path separately. Open once, check the opened object, stream under the declared limit with checked accounting, and reject growth or an unacceptable file type. Use the same bounded helper for each input class while preserving its own ceiling. Keep artifact digest verification and independent verifier ownership intact.

Accept with an ordinary signed fixture, empty and exact-limit cases, an over-limit stream, short/interrupted reads, and a controlled change between initial observation and EOF. Verify bounded consumption and stable refusal. Retain positive attestation, signature, and artifact counts for the known-good fixture.

## Integration failures on the reviewed PR head

### 11. Publish the retired-policy repair and synchronize the shipped artifact

The checked-in artifact lacked the candidate's retired-name helper. The pending source already has a 25-name migration table, valid replacement/lookalike coverage, and a CLI log-preservation regression. Confirm source identities against the retained checkpoint, inspect its terminal failure, and reuse its 96 policy tests, 13 CLI regressions, and eight mutation observations where identities match. Use the canonical generated-authority owner on the exact candidate, inspect every generated change and its terminal read-only checks, then exercise the shipped artifact under default discovery. Denied overrides must also reject retired names. Valid policies must retain behavior and previously valid logs must replay. [Pending repair record](ROADMAP.md) · [Hosted workspace failure](https://github.com/corbensorenson/genesisCode/actions/runs/37121847728/job/111199343358)

The earlier transaction lacked physical headroom even after discounting the generic reserve. Use measured pending growth, journal needs, available bytes, and active reservations for this operation. Reuse admissible results and select a fitting workspace or a smaller equivalent operation when pressure is real. Record the measured reason for any refusal and resume from a supported checkpoint. This plan introduces no fixed free-space threshold.

**Progress, 2026-11-27.** The repair and regenerated toolchain were published together at `cf6e17b41a6d9ee0fb77119b6dad0a1049db5e03`. The canonical transaction passed its 26 terminal read-only checks. The production CLI used the workspace-default artifact to accept a valid policy, reject retired names in a baseline and a denied override, and replay the preserved valid log. The artifact SHA-256 was `e52aa4a8d98f21f6956f05f0dfedb003f3cb5d018ba602caf1ee2c927d296b93`. These observations establish local behavior. Formal acceptance still requires the applicable independent evidence. [Published repair](https://github.com/corbensorenson/genesisCode/commit/cf6e17b41a6d9ee0fb77119b6dad0a1049db5e03)

**Hosted workspace follow-through.** The retired-policy regression passed on Linux at `cf6e17b4`. The same workspace job subsequently failed in `vcs_diff_then_apply_roundtrips_snapshot_bytes`. Its success fixture passes an absolute temporary path to `vcs diff --out`, while the command requires an output relative to the capability base. Apply in the same fixture also uses an absolute output. Exercise the public contract with base-relative destinations, compare the patch digest and reconstructed snapshot bytes, and keep absolute-path refusal with a byte-preservation control. Inspect the WASI fixture and test input-path and output-path contracts separately. Require the hosted workspace job to complete on the delivery revision. [Failed workspace job](https://github.com/corbensorenson/genesisCode/actions/runs/45983295717/job/140452388521) · [Native fixture](crates/gc_cli/tests/cli_vcs_diff_apply.rs) · [VCS CLI contract](crates/gc_cli_driver/src/cli_args/policy_gc_vcs_cmd.rs)

**Local integration blocker at the optimizer revision.** The changed-file test for the plan selected the full fast suite on `910117a7`. The filesystem path conformance test failed at its recursive scan of the effects crate. It encountered `to_string_lossy()` in the store-import cleanup assertion, in a module included only under `cfg(test)`. First enumerate all affected uses. For this fixture, match the temporary filename prefix without a lossy conversion and verify that deliberately leaving a staging file still fails the cleanup assertion. Keep coverage for forbidden production conversions and non-UTF-8 filenames. Run the affected import and path-conformance tests, then require the integration profile to finish. [Conformance scan](crates/gc_prelude/tests/prelude_text_path_profile_conformance.rs) · [Store import tests](crates/gc_effects/src/store/import_tests.rs)

### 12. Resolve the duplicate-major dependency failure

Trace the locked dependency graph for each affected target. At the baseline, `cap-fs-ext` reaches `io-lifetimes 3.0.1` and `fs-set-times` under `cap-primitives` reaches `2.0.4`. Prefer a compatible upstream version combination after checking the Rust version, platform support, and filesystem behavior. If both majors are required, follow the repository's existing exception process with exact scope, rationale, removal trigger, and review. Accept with locked graph diffs, filesystem regressions, and [the supply-chain guard](scripts/check_supply_chain.sh) passing on the hosted revision. [Hosted failure](https://github.com/corbensorenson/genesisCode/actions/runs/37121847728/job/111199343374)

### 13. Bring strict golden within the existing 480,000 ms budget

The observed run took 551,316 ms. The timer covers three Cargo builds plus fixture execution. Use the retained log to attribute build, bootstrap, package, and validator costs before selecting a change. Test compatible build reuse and redundant bootstrap elimination with exact feature, target, and artifact keys. Preserve the covered fixture inventory, assertions, toolchain identity, failure propagation, and declared cache conditions. Accept on the governed hosted class with the original timer boundaries and policy. Retain phase costs and the terminal report so a faster run can be explained. [Strict golden implementation](scripts/selfhost_strict_golden.sh) · [Hosted failure](https://github.com/corbensorenson/genesisCode/actions/runs/37121847728/job/111199343383)

**Hosted update, 2026-11-27.** The `cf6e17b4` strict run measured 594,771 ms against 480,000 ms. The standard job also stopped at GB-7 on an expired production-file waiver for `cmd_debug.rs`. Inventory every over-limit file and its dated disposition since the checker reports the first failure. Complete the applicable decomposition and parity work, or obtain an authorized owner review for any remaining exception. Re-run the unchanged budget guard on the candidate. [Strict run](https://github.com/corbensorenson/genesisCode/actions/runs/45983295717/job/140452389026) · [Standard job](https://github.com/corbensorenson/genesisCode/actions/runs/45983295717/job/140452389039)

The three reported builds took 57,280, 19,990 and 9,060 ms. Subtracting all three from the observed total leaves an estimated 508,441 ms, still 28,441 ms above budget. Measure fixture and bootstrap phases individually before selecting a runtime optimization. The same revision had three over-limit production files with October 31 review dates. They were `cmd_debug.rs` (1,038 lines), `host_bridge_runtime.rs` (1,984), and `runner_gpu_device_backend.rs` (1,120). Verify each file with its owner's parity gate and require the standard job to reach its later supply-chain assertions. [Strict job](https://github.com/corbensorenson/genesisCode/actions/runs/45983295717/job/140452389026) · [Standard job](https://github.com/corbensorenson/genesisCode/actions/runs/45983295717/job/140452389039)

### 14. Fit the documentation artifact within 33,554,432 bytes

The hosted render measured 35,536,690 bytes. Inventory the exact rendered revision by file, contributor, referring page, and publication requirement. Examine benchmark logs and custody material copied by [Quarto](./_quarto.yml). Move suitable large downloads to stable, identity-bound evidence locations or reduce redundant rendering while preserving public access to required material. Check relative links, deep links, search, offline requirements, downloads, and provenance. Accept with the existing [site validator](scripts/check_quarto_site.py), browser checks and size check on the same clean artifact. Retain a before/after byte breakdown and the published-content disposition. [Hosted failure](https://github.com/corbensorenson/genesisCode/actions/runs/37121847743/job/111199342910)

**Hosted prerequisite, 2026-11-27.** At `cf6e17b4`, both the documentation build and WebXR conformance stopped during Chromium installation. Playwright reported that it does not support Chromium on `ubuntu26.04-x64`. The documentation run therefore supplied no fresh artifact-size measurement. Check the locked browser tooling against the runner image, select a supported combination, and inspect every workflow using the same installer. Require both hosted jobs to reach and execute their browser assertions on the repaired revision, then measure that revision's rendered site against the existing ceiling. [Documentation run](https://github.com/corbensorenson/genesisCode/actions/runs/45983295879) · [WebXR job](https://github.com/corbensorenson/genesisCode/actions/runs/45983295717/job/140452389003)

The optimizer revision reproduced the Chromium installer failure on the same runner image. The docs build stopped before measuring the rendered artifact. [Documentation run for `910117a7`](https://github.com/corbensorenson/genesisCode/actions/runs/45989832581)

## Existing recovery obligations carried into acceptance

Use the full acceptance contracts and later dated progress in [ROADMAP §3.29](ROADMAP.md#329-correctness-recovery-roadmap-2026-10-01). Several fixes already have passing local controls. Identify the missing evidence for each row before scheduling more work.

| Row | What must be demonstrated at closure |
| --- | --- |
| F01 / P1.9 | Canonical symbol and term admission, lossless runtime identity, cross-tier capture identities and replay migration. Use item 6 for the remaining runtime work. |
| F02 / P1.10 | Filesystem authorization precedes creation. Denial leaves both trees intact, including under ancestor replacement. |
| F03 / P1.11 | Same-entry rename and refused replacement preserve data. Ordinary replacement follows the documented atomicity contract. |
| F04 / P1.12 | Removal acts on the authorized directory entry and preserves its link target. Record native/WASI behavior and supported refusals. |
| F05 / P1.13 | Empty/zero repetition takes constant work. Positive repetition and related count-driven primitives obey checked limits in applicable tiers. |
| F06 / P1.14 | Package verification uses the artifact-backed commit decision, binds the request, and preserves integrity and traversal ordering. The verifier detects restoration of the retired native oracle. |
| F08 / P1.16 | Every supported registry route enforces the authorized remote before further contact. Error and effect-log behavior agree across clients. |
| F10 | Bounded file getters use the opened object and enforce the configured byte ceiling throughout a read, including growth. |
| F11 | All transports verify requested content identity before publication. Late invalid data cannot partially install an unverified closure. Document permitted partial outcomes for destination I/O faults. |
| F07 / P1.15 | Natural join keeps a live server available. Explicit stop, request limit, error and drop terminate and reap the owned worker. |
| F09 | Native HTTP admission bounds connections, bodies, sessions, chunk indices, aggregate reservations and deadlines. Verify cancellation, reservation release and terminal outcomes. Item 8 covers the separate persistent file-upload boundary. |

## Evidence and definition of done

- [ ] For each numbered item, retain its baseline, affected entry points, exact revision/artifact/profile, change or reviewed falsification, positive and negative results, and independent evidence required by its owner. Show the observed result for the original reproducer. Source-only items need a confirming or falsifying observation.
- [ ] For each transaction, run focused controls and the owning guards. Inspect `bash scripts/test_changed_fast.sh --dry-run`; use the impacted route for ordinary changes or one canonical generated-authority transaction where its staged read-only checks cover the closure. Review the full generated diff. Record failures, recovery and the terminal result.
- [ ] Verify all eleven F rows and the eight linked P1 entries against their own acceptance contracts. Record dated evidence in the authoritative owners and regenerate derived views through their owner commands. Keep review recommendations, local E0 observations, and independent acceptance distinguishable.
- [ ] Identify the final commit, shipped toolchain digest, validation profiles, CI and docs run URLs, and reviewed evidence references. Required hosted integration, supply-chain, strict-golden, and docs checks pass for that commit. Verify the optimizer and package examples through production defaults on the delivered revision.
- [ ] Close this goal only after all fourteen items and the inherited obligations have accepted dispositions. A published plan, a green subset, or a successful artifact generator is an intermediate result. Any outstanding host, reviewer, or compatibility evidence remains explicitly open.
