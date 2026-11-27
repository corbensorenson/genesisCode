use std::collections::BTreeMap;
use std::fmt;

use gc_coreform::{Term, canonicalize_module, hash_module};
use gc_kernel::{
    EvalCtx, KernelError, KernelErrorKind, MemLimits, ResourceLimit, StepLimit, Value, eval_module,
    value_hash,
};
use gc_prelude::build_prelude;

mod pure_egg;
mod stage2_wasm;
pub use stage2_wasm::{
    Stage2CompileArtifact, Stage2CompileError, Stage2LoweringMode, Stage2ValidationReport,
    Stage2ValueKind, stage2_compile_module, stage2_validation_report,
};

/// Aggregate statistics from optimizer runs.
#[derive(Debug, Clone, Default)]
pub struct OptimizeStats {
    pub egg_runs: u64,
    pub iterations: u64,
    pub eclasses: u64,
    pub enodes: u64,
    pub rewrites_applied: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Default)]
pub struct OptimizeReport {
    pub changed: bool,
    pub stats: OptimizeStats,
}

/// A kernel budget failure on one of the two independently evaluated modules.
#[derive(Debug, Clone)]
pub struct Stage1Exhaustion {
    pub side: &'static str,
    pub kind: &'static str,
    pub resource: Option<ResourceLimit>,
}

#[derive(Debug, Clone)]
pub struct Stage1GateReport {
    pub obligation: String,
    pub ok: bool,
    /// Both observations stayed within budget and the forms or observed identities match.
    pub equivalent: bool,
    pub resource_exhaustion: Vec<Stage1Exhaustion>,
    pub original_module_hash: [u8; 32],
    pub transformed_module_hash: [u8; 32],
    pub original_value_hash: Option<[u8; 32]>,
    pub transformed_value_hash: Option<[u8; 32]>,
    pub errors: Vec<String>,
}

impl Stage1GateReport {
    pub fn resource_exhaustion_json(&self) -> serde_json::Value {
        self.resource_exhaustion
            .iter()
            .map(|failure| {
                let resource = failure.resource.as_ref();
                serde_json::json!({
                    "side": failure.side,
                    "kind": failure.kind,
                    "dimension": resource.map(|r| r.dimension),
                    "observed": resource.map(|r| r.observed),
                    "limit": resource.map(|r| r.limit),
                })
            })
            .collect()
    }

    /// The explicit Stage 1 gate additionally requires a pure result.
    pub fn accepts_transform(&self, require_pure: bool) -> bool {
        self.equivalent && (!require_pure || self.ok)
    }
}

#[derive(Debug, Clone)]
pub struct Stage1PipelineOutcome {
    pub transformed_forms: Vec<Term>,
    pub optimize_report: OptimizeReport,
    pub gate_report: Stage1GateReport,
}

#[derive(Debug, Clone)]
pub struct OptimizeCommandOutcome {
    pub optimized_forms: Vec<Term>,
    pub stage1: Stage1PipelineOutcome,
    pub stage2: Option<Stage2ValidationReport>,
    pub wasm_artifact: Option<Stage2CompileArtifact>,
    pub original_hash: [u8; 32],
    pub optimized_hash: [u8; 32],
    pub changed: bool,
}

#[derive(Debug, Clone)]
pub enum OptimizeCommandError {
    Stage1Build(String),
    Stage1Gate(Box<Stage1PipelineOutcome>),
    Stage2Gate(Box<Stage2ValidationReport>),
    Stage2Compile(Stage2CompileError),
}

impl fmt::Display for OptimizeCommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stage1Build(msg) => write!(f, "stage1/error: {msg}"),
            Self::Stage1Gate(_) => {
                write!(f, "core/obligation::stage1-validation failed")
            }
            Self::Stage2Gate(_) => write!(
                f,
                "core/obligation::translation-validation (stage2 CoreForm->WASM) failed"
            ),
            Self::Stage2Compile(e) => write!(f, "stage2/error: {e}"),
        }
    }
}

impl std::error::Error for OptimizeCommandError {}

fn hex32(h: [u8; 32]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for b in h {
        out.push(LUT[(b >> 4) as usize] as char);
        out.push(LUT[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn stage1_pipeline_json(out: &Stage1PipelineOutcome) -> serde_json::Value {
    serde_json::json!({
        "obligation": out.gate_report.obligation,
        "ok": out.gate_report.ok,
        "equivalent": out.gate_report.equivalent,
        "resource_exhaustion": out.gate_report.resource_exhaustion_json(),
        "errors": out.gate_report.errors,
        "original_module_hash": hex32(out.gate_report.original_module_hash),
        "transformed_module_hash": hex32(out.gate_report.transformed_module_hash),
        "original_value_hash": out.gate_report.original_value_hash.map(hex32),
        "transformed_value_hash": out.gate_report.transformed_value_hash.map(hex32),
        "egg_runs": out.optimize_report.stats.egg_runs,
        "egg_iterations": out.optimize_report.stats.iterations,
        "egg_eclasses": out.optimize_report.stats.eclasses,
        "egg_enodes": out.optimize_report.stats.enodes,
        "egg_rewrites_applied": out.optimize_report.stats.rewrites_applied,
    })
}

pub fn stage2_report_json(r: &Stage2ValidationReport) -> serde_json::Value {
    serde_json::json!({
        "obligation": r.obligation,
        "supported": r.supported,
        "ok": r.ok,
        "module_hash": hex32(r.module_hash),
        "lowering_mode": r.lowering_mode.map(|m| match m {
            Stage2LoweringMode::Strict => "strict",
            Stage2LoweringMode::ConstantFallback => "constant-fallback",
        }),
        "wasm_hash": r.wasm_hash.map(hex32),
        "value_kind": r.value_kind.map(|k| match k {
            Stage2ValueKind::Int => "int",
            Stage2ValueKind::Bool => "bool",
            Stage2ValueKind::Nil => "nil",
            Stage2ValueKind::Sym => "sym",
            Stage2ValueKind::Str => "str",
            Stage2ValueKind::Bytes => "bytes",
            Stage2ValueKind::Term => "term",
        }),
        "original_value_hash": r.original_value_hash.map(hex32),
        "wasm_value_hash": r.wasm_value_hash.map(hex32),
        "wasm_bytes_len": r.wasm_bytes_len,
        "errors": r.errors,
    })
}

/// Shared optimize command pipeline used by native and WASI CLIs.
///
/// This performs stage1 optimization + optional gate checks + optional stage2 analysis/compile.
pub fn optimize_command_pipeline(
    forms: &[Term],
    stage1_gate: bool,
    stage2_gate: bool,
    emit_wasm: bool,
) -> Result<OptimizeCommandOutcome, OptimizeCommandError> {
    optimize_command_pipeline_with_limits(
        forms,
        stage1_gate,
        stage2_gate,
        emit_wasm,
        StepLimit::Default,
        MemLimits::default(),
    )
}

/// Validate both Stage 1 observations under the selected profile before admitting output.
pub fn optimize_command_pipeline_with_limits(
    forms: &[Term],
    stage1_gate: bool,
    stage2_gate: bool,
    emit_wasm: bool,
    step_limit: StepLimit,
    mem_limits: MemLimits,
) -> Result<OptimizeCommandOutcome, OptimizeCommandError> {
    let stage1 = stage1_pipeline_with_limits(forms, step_limit, mem_limits)
        .map_err(|e| OptimizeCommandError::Stage1Build(e.to_string()))?;
    finish_optimize_command(stage1, stage1_gate, stage2_gate, emit_wasm)
}

fn finish_optimize_command(
    stage1: Stage1PipelineOutcome,
    stage1_gate: bool,
    stage2_gate: bool,
    emit_wasm: bool,
) -> Result<OptimizeCommandOutcome, OptimizeCommandError> {
    if !stage1.gate_report.accepts_transform(stage1_gate) {
        return Err(OptimizeCommandError::Stage1Gate(Box::new(stage1)));
    }

    let optimized_forms = stage1.transformed_forms.clone();
    let original_hash = stage1.gate_report.original_module_hash;
    let optimized_hash = stage1.gate_report.transformed_module_hash;
    let changed = optimized_hash != original_hash;

    let (stage2, wasm_artifact) = if stage2_gate || emit_wasm {
        let (report, artifact) = stage2_wasm::compile_validated(&optimized_forms)
            .map_err(OptimizeCommandError::Stage2Gate)?;
        (Some(report), emit_wasm.then_some(artifact))
    } else {
        (None, None)
    };

    Ok(OptimizeCommandOutcome {
        optimized_forms,
        stage1,
        stage2,
        wasm_artifact,
        original_hash,
        optimized_hash,
        changed,
    })
}

/// Stage-1 compiler pipeline (CoreForm -> CoreForm) with built-in validation gate report.
///
/// Pipeline:
/// 1. Conservative pure-subset optimization (`gc_opt` e-graph + local folds)
/// 2. Canonicalization for stable downstream hashing
/// 3. Validation gate report (`core/obligation::stage1-validation`) by evaluating original and
///    transformed modules and comparing pure result hashes.
///
/// The gate report is always produced. Callers decide whether a failed gate should hard-fail.
pub fn stage1_pipeline(forms: &[Term]) -> Result<Stage1PipelineOutcome, anyhow::Error> {
    stage1_pipeline_with_limits(forms, StepLimit::Default, MemLimits::default())
}

/// Optimize and validate with the caller's independent per-observation budgets.
pub fn stage1_pipeline_with_limits(
    forms: &[Term],
    step_limit: StepLimit,
    mem_limits: MemLimits,
) -> Result<Stage1PipelineOutcome, anyhow::Error> {
    let (opt_forms, optimize_report) = optimize_module_with_report(forms);
    let transformed_forms =
        canonicalize_module(opt_forms).map_err(|e| anyhow::anyhow!("stage1 canonicalize: {e}"))?;
    let gate_report =
        stage1_validation_report_with_limits(forms, &transformed_forms, step_limit, mem_limits);
    Ok(Stage1PipelineOutcome {
        transformed_forms,
        optimize_report,
        gate_report,
    })
}

/// Validation gate used by stage-1 transforms.
///
/// `ok=true` only when both modules evaluate to pure values and their value hashes match.
pub fn stage1_validation_report(original: &[Term], transformed: &[Term]) -> Stage1GateReport {
    stage1_validation_report_with_limits(
        original,
        transformed,
        StepLimit::Default,
        MemLimits::default(),
    )
}

/// Compare the original and candidate in fresh, equally limited kernel contexts.
pub fn stage1_validation_report_with_limits(
    original: &[Term],
    transformed: &[Term],
    step_limit: StepLimit,
    mem_limits: MemLimits,
) -> Stage1GateReport {
    let original_module_hash = hash_module(original);
    let transformed_module_hash = hash_module(transformed);
    let mut errors = Vec::new();

    let original_eval = stage1_observation(original, step_limit, mem_limits);
    let transformed_eval = stage1_observation(transformed, step_limit, mem_limits);
    let mut resource_exhaustion = Vec::new();
    for (side, observation) in [
        ("original", &original_eval),
        ("transformed", &transformed_eval),
    ] {
        if let Err(error) = observation {
            errors.push(format!("{side} module is not gate-valid: {error}"));
            if let ObservationError::Evaluation(error) = error {
                let kind = match error.kind {
                    KernelErrorKind::StepLimit => "step-limit",
                    KernelErrorKind::MemoryLimit => "memory-limit",
                    _ => continue,
                };
                resource_exhaustion.push(Stage1Exhaustion {
                    side,
                    kind,
                    resource: error.resource_limit.clone(),
                });
            }
        }
    }
    let equivalent = resource_exhaustion.is_empty()
        && (original == transformed
            || matches!(
                (&original_eval, &transformed_eval),
                (Ok(a), Ok(b)) | (Err(ObservationError::Effect(a)), Err(ObservationError::Effect(b))) if a == b
            ));

    let original_value_hash = original_eval.as_ref().ok().copied();
    let transformed_value_hash = transformed_eval.as_ref().ok().copied();

    if let (Err(ObservationError::Effect(a)), Err(ObservationError::Effect(b))) =
        (&original_eval, &transformed_eval)
        && a != b
    {
        errors.push("effect program identity mismatch after stage1 transform".to_string());
    }

    if let (Ok(a), Ok(b)) = (original_eval, transformed_eval)
        && a != b
    {
        errors.push("pure value hash mismatch after stage1 transform".to_string());
    }

    Stage1GateReport {
        obligation: "core/obligation::stage1-validation".to_string(),
        ok: errors.is_empty(),
        equivalent,
        resource_exhaustion,
        original_module_hash,
        transformed_module_hash,
        original_value_hash,
        transformed_value_hash,
        errors,
    }
}

enum ObservationError {
    Evaluation(KernelError),
    Effect([u8; 32]),
}

impl fmt::Display for ObservationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Evaluation(error) => fmt::Display::fmt(error, f),
            Self::Effect(_) => f.write_str("effect program produced (not pure)"),
        }
    }
}

fn stage1_observation(
    forms: &[Term],
    step_limit: StepLimit,
    mem_limits: MemLimits,
) -> Result<[u8; 32], ObservationError> {
    let mut ctx = EvalCtx::with_step_limit(step_limit.resolve());
    ctx.set_mem_limits(mem_limits);
    let prelude = build_prelude(&mut ctx);
    let mut env = prelude.env;
    let v = eval_module(&mut ctx, &mut env, forms).map_err(|mut error| {
        if matches!(error.kind, KernelErrorKind::StepLimit) {
            error.resource_limit = ctx.step_limit.map(|limit| ResourceLimit {
                dimension: "steps",
                observed: ctx.steps,
                limit,
            });
        }
        ObservationError::Evaluation(error)
    })?;
    let hash = value_hash(&v);
    if matches!(v, Value::EffectProgram(_)) {
        return Err(ObservationError::Effect(hash));
    }
    Ok(hash)
}

/// Optimize a CoreForm module by rewriting only conservative pure fragments.
///
/// This optimizer intentionally does *not* cross or rewrite through:
/// - `seal`, `unseal`
/// - `core/effect::*`
/// - `core/contract::*`
///
/// It uses an e-graph optimizer for a small pure subset (integer prim ops + `if`),
/// and falls back to structural recursion elsewhere. Extraction is deterministic.
pub fn optimize_module(forms: &[Term]) -> Vec<Term> {
    optimize_module_with_report(forms).0
}

pub fn optimize_module_with_report(forms: &[Term]) -> (Vec<Term>, OptimizeReport) {
    let mut r = OptimizeReport::default();
    let out: Vec<Term> = forms.iter().map(|t| optimize_topform(t, &mut r)).collect();
    r.changed = out != forms;
    (out, r)
}

fn optimize_topform(t: &Term, report: &mut OptimizeReport) -> Term {
    let Some(items) = t.as_proper_list() else {
        return optimize_term(t, report);
    };
    if items.len() == 3
        && matches!(items[0], Term::Symbol(s) if s == "def")
        && let Term::Symbol(name) = items[1]
    {
        return Term::list(vec![
            Term::Symbol("def".to_string()),
            Term::Symbol(name.clone()),
            optimize_term(items[2], report),
        ]);
    }
    optimize_term(t, report)
}

fn optimize_term(t: &Term, report: &mut OptimizeReport) -> Term {
    // Fast path: try the e-graph optimizer on pure fragments.
    if let Some(out) = optimize_pure_fragment_egg(t, report) {
        return out;
    }

    // Atoms
    match t {
        Term::Nil
        | Term::Bool(_)
        | Term::Int(_)
        | Term::Str(_)
        | Term::Bytes(_)
        | Term::Symbol(_) => return t.clone(),
        Term::Vector(_) => return t.clone(), // vectors are treated as data
        Term::Map(m) => {
            // map keys are data, map values are code
            let mut out = std::collections::BTreeMap::new();
            for (k, v) in m.iter() {
                out.insert(k.clone(), optimize_term(v, report));
            }
            return Term::Map(out);
        }
        Term::Pair(_, _) => {}
    }

    let Some(items) = t.as_proper_list() else {
        return t.clone();
    };
    if items.is_empty() {
        return Term::Nil;
    }

    // Special forms.
    if let Term::Symbol(h) = items[0] {
        match h.as_str() {
            "quote" => return t.clone(), // don't optimize data
            "fn" => {
                if items.len() >= 3 {
                    let mut xs = Vec::new();
                    xs.push(Term::Symbol("fn".to_string()));
                    xs.push(items[1].clone()); // params list is data-ish
                    for b in items.iter().skip(2) {
                        xs.push(optimize_term(b, report));
                    }
                    return Term::list(xs);
                }
                return t.clone();
            }
            "if" => {
                if items.len() == 4 {
                    let c = optimize_term(items[1], report);
                    let tt = optimize_term(items[2], report);
                    let ee = optimize_term(items[3], report);
                    if is_falsey(&c) {
                        return ee;
                    }
                    if is_truthy_literal(&c) {
                        return tt;
                    }
                    return Term::list(vec![Term::Symbol("if".to_string()), c, tt, ee]);
                }
                return t.clone();
            }
            "begin" => {
                if items.len() == 2 {
                    return optimize_term(items[1], report);
                }
                let mut xs = Vec::new();
                xs.push(Term::Symbol("begin".to_string()));
                for e in items.iter().skip(1) {
                    xs.push(optimize_term(e, report));
                }
                return Term::list(xs);
            }
            "let" => {
                // Keep bindings, optimize RHS and body.
                if items.len() >= 3 {
                    let binds = items[1].clone();
                    let binds_opt = optimize_let_binds(&binds, report);
                    let mut xs = Vec::new();
                    xs.push(Term::Symbol("let".to_string()));
                    xs.push(binds_opt);
                    for b in items.iter().skip(2) {
                        xs.push(optimize_term(b, report));
                    }
                    return Term::list(xs);
                }
                return t.clone();
            }
            "prim" => {
                return optimize_prim(items, report);
            }
            "seal" | "unseal" => return t.clone(), // opaque
            _ => {}
        }
    }

    // Treat `core/effect::*` and `core/contract::*` as opaque calls.
    if let Some((head, _args)) = flatten_app(t)
        && matches!(
            head,
            Term::Symbol(ref s)
                if s.starts_with("core/effect::") || s.starts_with("core/contract::")
        )
    {
        return t.clone();
    }

    // General application: optimize children.
    let mut xs = Vec::new();
    for it in items {
        xs.push(optimize_term(it, report));
    }
    Term::list(xs)
}

fn optimize_let_binds(binds: &Term, report: &mut OptimizeReport) -> Term {
    let Some(items) = binds.as_proper_list() else {
        return binds.clone();
    };
    let mut out = Vec::new();
    for b in items {
        let Some(pair) = b.as_proper_list() else {
            out.push(b.clone());
            continue;
        };
        if pair.len() != 2 {
            out.push(b.clone());
            continue;
        }
        let name = pair[0].clone();
        let rhs = optimize_term(pair[1], report);
        out.push(Term::list(vec![name, rhs]));
    }
    Term::list(out)
}

fn optimize_prim(items: Vec<&Term>, report: &mut OptimizeReport) -> Term {
    if items.len() < 2 {
        return Term::list(items.into_iter().cloned().collect());
    }
    let Term::Symbol(op) = items[1] else {
        // malformed; still optimize args
        let mut xs = Vec::new();
        xs.push(Term::Symbol("prim".to_string()));
        for a in items.iter().skip(1) {
            xs.push(optimize_term(a, report));
        }
        return Term::list(xs);
    };
    let mut args: Vec<Term> = items
        .iter()
        .skip(2)
        .map(|a| optimize_term(a, report))
        .collect();

    // An integer primitive can fail on a dynamically typed operand, even for x + 0.
    if let [Term::Int(a), Term::Int(b)] = args.as_slice() {
        match op.as_str() {
            "int/add" => return Term::Int(a + b),
            "int/sub" => return Term::Int(a - b),
            "int/mul" => return Term::Int(a * b),
            "int/eq?" => return Term::Bool(a == b),
            "int/lt?" => return Term::Bool(a < b),
            _ => {}
        }
    }

    let mut out = Vec::new();
    out.push(Term::Symbol("prim".to_string()));
    out.push(Term::Symbol(op.clone()));
    out.append(&mut args);
    Term::list(out)
}

fn optimize_pure_fragment_egg(t: &Term, report: &mut OptimizeReport) -> Option<Term> {
    pure_egg::optimize_pure_fragment_egg(t, report)
}

fn is_falsey(t: &Term) -> bool {
    matches!(t, Term::Nil | Term::Bool(false))
}

fn is_truthy_literal(t: &Term) -> bool {
    matches!(
        t,
        Term::Bool(true) | Term::Int(_) | Term::Str(_) | Term::Bytes(_)
    )
}

fn flatten_app(t: &Term) -> Option<(Term, Vec<Term>)> {
    let items = t.as_proper_list()?;
    if items.len() == 2 {
        let f = items[0].clone();
        let x = items[1].clone();
        if let Some((head, mut args)) = flatten_app(&f) {
            args.push(x);
            return Some((head, args));
        }
        return Some((f, vec![x]));
    }
    if !items.is_empty() {
        let head = items[0].clone();
        let args = items.into_iter().skip(1).cloned().collect();
        return Some((head, args));
    }
    None
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
