# Optimizer (gc_opt) v0.2

This document is normative for the behavior and evidence emitted by the v0.2 optimizer.

## Scope

The optimizer rewrites CoreForm terms in a **conservative pure subset**. It must never change
observable behavior of programs that run under the v0.2 kernel.

The optimizer operates over parsed+canonicalized CoreForm `Term` modules (`.gc`), and produces a
new CoreForm module that is also canonicalizable.

## Purity Boundary (Must Not Cross)

The optimizer must treat the following as **opaque** boundaries and must not rewrite through them:

- `(seal ...)` / `(unseal ...)`
- any application whose head is a symbol with prefix:
  - `core/effect::`
  - `core/contract::`

Additionally, the optimizer must not rewrite inside `(quote datum)`.

`CONTRACT_COMPOSITION_PROFILE_v0.1.md` may report a public interface as optimization-eligible only
when it is concrete, shape/effect closed, pure, refinement-free, contract-free, and monomorphic.
That report is a necessary admission fact for transformations relying on the interface, never a
rewrite authorization or equivalence proof. All rules in this document and exact-artifact
translation validation still apply; runtime dispatch shapes and static interface identities cannot
substitute for one another.

## Rewritten Subset

The v0.2 optimizer uses `egg` (e-graphs) to optimize only expressions that can be represented in
the `PureLang` grammar:

- integer literals
- boolean literals
- variables (symbols)
- `(if c t e)` where `c`, `t`, and `e` are each representable in `PureLang`
- `(prim int/add a b)` / `int/sub` / `int/mul` / `int/eq?` / `int/lt?` where `a` and `b` are each
  representable in `PureLang`

Everything else is optimized by structural recursion plus local constant-folding for `prim int/*`
and literal `if` conditions.

All integer folding uses arbitrary-precision values from the normative numeric profile; narrowing,
wrapping, saturation, or host-word-dependent folding is invalid. `int/div` and `int/mod` remain
outside the current rewrite grammar and therefore retain reference-kernel Euclidean semantics.

## Determinism Requirements

Optimization results must be deterministic across platforms and runs.

### E-Graph Limits

The optimizer must cap e-graph search to ensure termination:

- `iter_limit = 8`
- `node_limit = 50_000`

### Deterministic Extraction

When multiple equivalent forms exist in the e-graph, the extracted "best" expression must be chosen
deterministically.

The v0.2 extractor uses a cost function that orders candidates by:

1. smaller node count
2. a deterministic structural `repr` string as a tiebreaker

### Rewrite Statistics

Rewrite stats emitted by tools must be stable:

- rewrite names are strings (not `egg::Symbol`)
- stats maps are emitted in a stable order (Rust `BTreeMap`)

## Rewrite Set (v0.2)

Integer arithmetic and comparisons fold when both operands are proven integer constants.
This includes identities, annihilators and self-comparisons on known integers. A variable may be
unbound or contain another type. The primitive must retain its type check and operand evaluation
order wherever those facts are unknown.

A conditional selects its known branch for a literal boolean or another proven literal truth
value. A symbol in expression position performs a lookup. A symbol inside a quote is data.
The structural folder and the e-graph must preserve the chosen branch and any failure while
evaluating the condition.

## CLI Evidence

`genesis optimize --json` must emit a `genesis/optimize-v0.2` JSON object that includes:

- `changed: bool`
- `original_hash: 64-hex`
- `optimized_hash: 64-hex`
- optimizer stats:
  - `egg_runs`, `egg_iterations`, `egg_eclasses`, `egg_enodes`
  - `egg_rewrites_applied: { <rewrite_name>: <count>, ... }`

## Stage 2 Artifact Boundary

The `optimize` and `eval` commands, when using a Stage 1 candidate, require evidence relating it to the
original input. Identical CoreForm terms establish an unchanged input. For changed forms,
the kernel must produce matching pure value hashes or matching effect-program identities.
Each Stage 1 evaluation starts with fresh counters and the caller's full step and memory
limits. Prelude initialization is excluded. Exhaustion on either side rejects the transform,
including when the forms are identical or the caller only requests optimized source.
The Stage 1 report records failures in `resource_exhaustion`, in original-then-transformed
order. Each record identifies the `side`, `kind` (`step-limit` or `memory-limit`), and
the kernel's `dimension`, `observed`, and `limit` when available. A host allocation
failure can lack a numerical limit. A successful observation uses an empty failure list.
The default library profile uses the kernel's default step limit. Explicit unlimited steps
preserve any selected memory limits. Trusted toolchain rebuilds retain their unlimited step
profile. A seed summary carries no memory-budget evidence, so a rebuild with explicit
memory limits evaluates the sources again before writing the artifact.

An effect observation constructs the program without running its requests. The explicit
Stage 1 gate additionally requires a pure result. The Stage 1 JSON fields `equivalent`
and `ok` report these two decisions respectively. A rejected transform exits with an
obligation failure before writing optimized source or Wasm.

Stage 2 is a non-authoritative Wasm candidate tier. It may internally lower an accepted subset to
`i64`, but `Int` remains arbitrary precision. Every `emit_wasm` command must first produce a
successful `core/obligation::translation-validation` report for the exact transformed module.
Unsupported lowering, out-of-range values, result drift, or value-hash drift rejects emission even
when the caller did not separately request `stage2_gate`. Direct compiler API output is a candidate
only and has no execution, publication, or release authority without that report.

The validator executes the compiled candidate using its associated result tables. On success
the emitter writes the bytes of that same candidate.
When a command requests both Wasm and optimized source, their destinations must identify
distinct files. Check both destinations before replacing any existing bytes. A naming
conflict returns `io/write`, preserves existing contents, and leaves missing outputs absent.
The host filesystem determines whether two spellings refer to the same file.

See `docs/spec/NUMERIC_PROFILE_v0.1.md` for the complete numeric contract.
