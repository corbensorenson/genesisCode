use std::collections::BTreeMap;

use gc_coreform::{Term, TermOrdKey, print_term};
use gc_kernel::{
    RUNTIME_VALUE_HASH_PROFILE_ID, RUNTIME_VALUE_HASH_V03_PROFILE_ID, RuntimeHashProfile,
};
use num_traits::ToPrimitive;

use crate::error::EffectsError;

pub const GCLOG_LEGACY_VERSION: u64 = 2;
pub const GCLOG_V3_VERSION: u64 = 3;
pub const GCLOG_V4_VERSION: u64 = 4;
pub const GCLOG_CURRENT_VERSION: u64 = 5;
pub const GCLOG_PROFILE_ID: &str = "genesis/effect-log/v5";

fn declared_hash_profile(version: u64) -> Option<&'static str> {
    match version {
        GCLOG_V4_VERSION => Some(RUNTIME_VALUE_HASH_V03_PROFILE_ID),
        GCLOG_CURRENT_VERSION => Some(RUNTIME_VALUE_HASH_PROFILE_ID),
        _ => None,
    }
}

pub fn runtime_hash_profile_for_log_version(
    version: u64,
) -> Result<RuntimeHashProfile, EffectsError> {
    match version {
        GCLOG_V3_VERSION => Ok(RuntimeHashProfile::LegacyV02),
        GCLOG_V4_VERSION => Ok(RuntimeHashProfile::V03),
        GCLOG_CURRENT_VERSION => Ok(RuntimeHashProfile::CURRENT),
        GCLOG_LEGACY_VERSION => Err(EffectsError::ReplayRejected {
            code: "replay/historical-log-profile".to_string(),
            message: "version 2 requires its authenticated original toolchain for replay"
                .to_string(),
        }),
        _ => Err(EffectsError::Log(format!(
            "unsupported gclog :version {version}"
        ))),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoggedResp {
    Ok(Term),
    Error(Term),
    OkArtifact { artifact: String },
    ErrorArtifact { artifact: String },
    OkBytesArtifact { artifact: String },
    ErrorBytesArtifact { artifact: String },
}

#[derive(Debug, Clone)]
pub struct EffectLogEntry {
    pub i: u64,
    pub op: String,
    pub payload_h: [u8; 32],
    pub cont_h: [u8; 32],
    pub req_h: [u8; 32],
    pub task_id: Option<String>,
    pub parent_task: Option<String>,
    pub schedule_step: Option<u64>,
    pub await_edge: Option<String>,
    pub decision: Decision,
    pub cap: Term,
    pub resp: LoggedResp,
    pub resp_h: [u8; 32],
}

#[derive(Debug, Clone)]
pub struct EffectLog {
    pub version: u64,
    pub program_hash: [u8; 32],
    pub toolchain: String,
    pub entries: Vec<EffectLogEntry>,
}

impl EffectLog {
    pub fn to_term(&self) -> Term {
        let mut m = BTreeMap::new();
        m.insert(
            TermOrdKey(Term::Symbol(":version".to_string())),
            Term::Int((self.version as i64).into()),
        );
        if let Some(profile) = declared_hash_profile(self.version) {
            m.insert(
                TermOrdKey(Term::symbol(":value-hash-profile")),
                Term::Str(profile.to_string()),
            );
        }
        m.insert(
            TermOrdKey(Term::Symbol(":program-hash".to_string())),
            Term::Bytes(self.program_hash.to_vec().into()),
        );
        m.insert(
            TermOrdKey(Term::Symbol(":toolchain".to_string())),
            Term::Str(self.toolchain.clone()),
        );
        let entries: Vec<Term> = self.entries.iter().map(|e| e.to_term()).collect();
        m.insert(
            TermOrdKey(Term::Symbol(":entries".to_string())),
            Term::Vector(entries),
        );
        Term::Map(m)
    }

    pub fn from_term(t: &Term) -> Result<Self, EffectsError> {
        let Term::Map(m) = t else {
            return Err(EffectsError::Log("gclog must be a map".to_string()));
        };
        let version = get_int(m, ":version")?
            .ok_or_else(|| EffectsError::Log("missing gclog :version".to_string()))?;
        if !matches!(
            version,
            GCLOG_LEGACY_VERSION | GCLOG_V3_VERSION | GCLOG_V4_VERSION | GCLOG_CURRENT_VERSION
        ) {
            return Err(EffectsError::Log(format!(
                "unsupported gclog :version {version} (expected a version from {GCLOG_LEGACY_VERSION} through {GCLOG_CURRENT_VERSION})"
            )));
        }
        match (
            declared_hash_profile(version),
            map_get(m, ":value-hash-profile"),
        ) {
            (Some(expected), Some(Term::Str(profile))) if profile == expected => {}
            (Some(expected), _) => {
                return Err(EffectsError::Log(format!(
                    "version {version} requires :value-hash-profile {expected}"
                )));
            }
            (None, None) => {}
            (None, Some(_)) => {
                return Err(EffectsError::Log(format!(
                    "version {version} cannot declare :value-hash-profile"
                )));
            }
        }
        let program_hash = get_bytes32(m, ":program-hash")?;
        let toolchain = get_str(m, ":toolchain")?.unwrap_or_else(|| "unknown".to_string());
        let entries_t = map_get(m, ":entries")
            .ok_or_else(|| EffectsError::Log("missing :entries".to_string()))?;
        let Term::Vector(xs) = entries_t else {
            return Err(EffectsError::Log(":entries must be a vector".to_string()));
        };
        let mut entries = Vec::with_capacity(xs.len());
        for x in xs {
            entries.push(EffectLogEntry::from_term(x)?);
        }
        Ok(Self {
            version,
            program_hash,
            toolchain,
            entries,
        })
    }

    pub fn to_string_canonical(&self) -> String {
        print_term(&self.to_term())
    }

    pub(crate) fn replay_hash_profile(
        &self,
        context: RuntimeHashProfile,
    ) -> Result<RuntimeHashProfile, EffectsError> {
        let profile = runtime_hash_profile_for_log_version(self.version)?;
        if context != profile {
            return Err(EffectsError::ReplayMismatch(
                "program evaluation profile differs from the effect log".to_string(),
            ));
        }
        Ok(profile)
    }
}

impl EffectLogEntry {
    pub fn to_term(&self) -> Term {
        let mut m = BTreeMap::new();
        m.insert(
            TermOrdKey(Term::Symbol(":i".to_string())),
            Term::Int((self.i as i64).into()),
        );
        m.insert(
            TermOrdKey(Term::Symbol(":op".to_string())),
            Term::Symbol(self.op.clone()),
        );
        m.insert(
            TermOrdKey(Term::Symbol(":payload-h".to_string())),
            Term::Bytes(self.payload_h.to_vec().into()),
        );
        m.insert(
            TermOrdKey(Term::Symbol(":cont-h".to_string())),
            Term::Bytes(self.cont_h.to_vec().into()),
        );
        m.insert(
            TermOrdKey(Term::Symbol(":req-h".to_string())),
            Term::Bytes(self.req_h.to_vec().into()),
        );
        if let Some(task_id) = &self.task_id {
            m.insert(
                TermOrdKey(Term::Symbol(":task-id".to_string())),
                Term::Str(task_id.clone()),
            );
        }
        if let Some(parent_task) = &self.parent_task {
            m.insert(
                TermOrdKey(Term::Symbol(":parent-task".to_string())),
                Term::Str(parent_task.clone()),
            );
        }
        if let Some(schedule_step) = self.schedule_step {
            m.insert(
                TermOrdKey(Term::Symbol(":schedule-step".to_string())),
                Term::Int((schedule_step as i64).into()),
            );
        }
        if let Some(await_edge) = &self.await_edge {
            m.insert(
                TermOrdKey(Term::Symbol(":await-edge".to_string())),
                Term::Str(await_edge.clone()),
            );
        }
        m.insert(
            TermOrdKey(Term::Symbol(":decision".to_string())),
            Term::Symbol(match self.decision {
                Decision::Allow => ":allow".to_string(),
                Decision::Deny => ":deny".to_string(),
            }),
        );
        m.insert(
            TermOrdKey(Term::Symbol(":cap".to_string())),
            self.cap.clone(),
        );
        m.insert(
            TermOrdKey(Term::Symbol(":resp".to_string())),
            match &self.resp {
                LoggedResp::Ok(v) => resp_tag("ok", v),
                LoggedResp::Error(v) => resp_tag("error", v),
                LoggedResp::OkArtifact { artifact } => resp_artifact_tag("ok-artifact", artifact),
                LoggedResp::ErrorArtifact { artifact } => {
                    resp_artifact_tag("error-artifact", artifact)
                }
                LoggedResp::OkBytesArtifact { artifact } => {
                    resp_artifact_tag("ok-bytes-artifact", artifact)
                }
                LoggedResp::ErrorBytesArtifact { artifact } => {
                    resp_artifact_tag("error-bytes-artifact", artifact)
                }
            },
        );
        m.insert(
            TermOrdKey(Term::Symbol(":resp-h".to_string())),
            Term::Bytes(self.resp_h.to_vec().into()),
        );
        Term::Map(m)
    }

    pub fn from_term(t: &Term) -> Result<Self, EffectsError> {
        let Term::Map(m) = t else {
            return Err(EffectsError::Log("entry must be a map".to_string()));
        };
        let i =
            get_int(m, ":i")?.ok_or_else(|| EffectsError::Log("entry missing :i".to_string()))?;
        let op = match map_get(m, ":op") {
            Some(Term::Symbol(s)) => s.clone(),
            Some(x) => {
                return Err(EffectsError::Log(format!(
                    ":op must be symbol, got {}",
                    print_term(x)
                )));
            }
            None => return Err(EffectsError::Log("entry missing :op".to_string())),
        };
        let payload_h = get_bytes32(m, ":payload-h")?;
        let cont_h = get_bytes32(m, ":cont-h")?;
        let req_h = get_bytes32(m, ":req-h")?;
        let task_id = get_str_or_symbol(m, ":task-id")?;
        let parent_task = get_str_or_symbol(m, ":parent-task")?;
        let schedule_step = get_int(m, ":schedule-step")?;
        let await_edge = get_str_or_symbol(m, ":await-edge")?;
        let decision = match map_get(m, ":decision") {
            Some(Term::Symbol(s)) if s == ":allow" => Decision::Allow,
            Some(Term::Symbol(s)) if s == ":deny" => Decision::Deny,
            Some(x) => {
                return Err(EffectsError::Log(format!(
                    ":decision must be :allow or :deny, got {}",
                    print_term(x)
                )));
            }
            None => return Err(EffectsError::Log("entry missing :decision".to_string())),
        };
        let cap = map_get(m, ":cap").cloned().unwrap_or(Term::Nil);
        let resp_t = map_get(m, ":resp")
            .ok_or_else(|| EffectsError::Log("entry missing :resp".to_string()))?;
        let resp = parse_resp(resp_t)?;
        let resp_h = get_bytes32(m, ":resp-h")?;
        Ok(Self {
            i,
            op,
            payload_h,
            cont_h,
            req_h,
            task_id,
            parent_task,
            schedule_step,
            await_edge,
            decision,
            cap,
            resp,
            resp_h,
        })
    }
}

fn resp_tag(kind: &str, value: &Term) -> Term {
    let mut m = BTreeMap::new();
    m.insert(
        TermOrdKey(Term::Symbol(":kind".to_string())),
        Term::Symbol(format!(":{kind}")),
    );
    m.insert(
        TermOrdKey(Term::Symbol(":value".to_string())),
        value.clone(),
    );
    Term::Map(m)
}

fn resp_artifact_tag(kind: &str, artifact: &str) -> Term {
    let mut m = BTreeMap::new();
    m.insert(
        TermOrdKey(Term::Symbol(":kind".to_string())),
        Term::Symbol(format!(":{kind}")),
    );
    m.insert(
        TermOrdKey(Term::Symbol(":artifact".to_string())),
        Term::Str(artifact.to_string()),
    );
    Term::Map(m)
}

fn parse_resp(t: &Term) -> Result<LoggedResp, EffectsError> {
    let Term::Map(m) = t else {
        return Err(EffectsError::Log(":resp must be a map".to_string()));
    };
    let kind = match map_get(m, ":kind") {
        Some(Term::Symbol(s)) => s.as_str(),
        Some(x) => {
            return Err(EffectsError::Log(format!(
                ":resp :kind must be symbol, got {}",
                print_term(x)
            )));
        }
        None => return Err(EffectsError::Log(":resp missing :kind".to_string())),
    };
    match kind {
        ":ok" | ":error" => {
            let value = map_get(m, ":value")
                .ok_or_else(|| EffectsError::Log(":resp missing :value".to_string()))?
                .clone();
            match kind {
                ":ok" => Ok(LoggedResp::Ok(value)),
                ":error" => Ok(LoggedResp::Error(value)),
                _ => Err(EffectsError::Log(format!(
                    "unsupported inline resp kind {kind}"
                ))),
            }
        }
        ":ok-artifact" | ":error-artifact" | ":ok-bytes-artifact" | ":error-bytes-artifact" => {
            let artifact = map_get(m, ":artifact")
                .ok_or_else(|| EffectsError::Log(":resp missing :artifact".to_string()))?;
            let Term::Str(hex) = artifact else {
                return Err(EffectsError::Log(format!(
                    ":resp :artifact must be string, got {}",
                    print_term(artifact)
                )));
            };
            match kind {
                ":ok-artifact" => Ok(LoggedResp::OkArtifact {
                    artifact: hex.clone(),
                }),
                ":error-artifact" => Ok(LoggedResp::ErrorArtifact {
                    artifact: hex.clone(),
                }),
                ":ok-bytes-artifact" => Ok(LoggedResp::OkBytesArtifact {
                    artifact: hex.clone(),
                }),
                ":error-bytes-artifact" => Ok(LoggedResp::ErrorBytesArtifact {
                    artifact: hex.clone(),
                }),
                _ => Err(EffectsError::Log(format!(
                    "unsupported artifact resp kind {kind}"
                ))),
            }
        }
        _ => Err(EffectsError::Log(format!("unknown resp kind {kind}"))),
    }
}

fn map_get<'a>(m: &'a BTreeMap<TermOrdKey, Term>, k: &str) -> Option<&'a Term> {
    m.get(&TermOrdKey(Term::Symbol(k.to_string())))
}

fn get_int(m: &BTreeMap<TermOrdKey, Term>, k: &str) -> Result<Option<u64>, EffectsError> {
    match map_get(m, k) {
        None => Ok(None),
        Some(Term::Int(i)) => {
            Ok(Some(i.to_u64().ok_or_else(|| {
                EffectsError::Log(format!("{k} out of range"))
            })?))
        }
        Some(x) => Err(EffectsError::Log(format!(
            "{k} must be int, got {}",
            print_term(x)
        ))),
    }
}

fn get_str(m: &BTreeMap<TermOrdKey, Term>, k: &str) -> Result<Option<String>, EffectsError> {
    match map_get(m, k) {
        None => Ok(None),
        Some(Term::Str(s)) => Ok(Some(s.clone())),
        Some(x) => Err(EffectsError::Log(format!(
            "{k} must be string, got {}",
            print_term(x)
        ))),
    }
}

fn get_str_or_symbol(
    m: &BTreeMap<TermOrdKey, Term>,
    k: &str,
) -> Result<Option<String>, EffectsError> {
    match map_get(m, k) {
        None => Ok(None),
        Some(Term::Str(s)) => Ok(Some(s.clone())),
        Some(Term::Symbol(s)) => Ok(Some(s.clone())),
        Some(x) => Err(EffectsError::Log(format!(
            "{k} must be string or symbol, got {}",
            print_term(x)
        ))),
    }
}

fn get_bytes32(m: &BTreeMap<TermOrdKey, Term>, k: &str) -> Result<[u8; 32], EffectsError> {
    match map_get(m, k) {
        Some(Term::Bytes(b)) if b.len() == 32 => {
            let mut out = [0u8; 32];
            out.copy_from_slice(b);
            Ok(out)
        }
        Some(Term::Bytes(b)) => Err(EffectsError::Log(format!(
            "{k} must be 32 bytes, got {} bytes",
            b.len()
        ))),
        Some(x) => Err(EffectsError::Log(format!(
            "{k} must be bytes, got {}",
            print_term(x)
        ))),
        None => Err(EffectsError::Log(format!("missing {k}"))),
    }
}

#[cfg(test)]
mod version_tests {
    use std::collections::BTreeMap;

    use gc_coreform::{Term, TermOrdKey};

    use super::{
        EffectLog, GCLOG_CURRENT_VERSION, GCLOG_LEGACY_VERSION, GCLOG_V3_VERSION, GCLOG_V4_VERSION,
        RUNTIME_VALUE_HASH_PROFILE_ID, RUNTIME_VALUE_HASH_V03_PROFILE_ID,
        runtime_hash_profile_for_log_version,
    };

    fn minimal_log(version: Option<u64>, profile: Option<&str>) -> Term {
        let mut map = BTreeMap::new();
        if let Some(version) = version {
            map.insert(
                TermOrdKey(Term::symbol(":version")),
                Term::Int((version as i64).into()),
            );
        }
        if let Some(profile) = profile {
            map.insert(
                TermOrdKey(Term::symbol(":value-hash-profile")),
                Term::Str(profile.into()),
            );
        }
        map.insert(
            TermOrdKey(Term::symbol(":program-hash")),
            Term::Bytes(vec![0; 32].into()),
        );
        map.insert(
            TermOrdKey(Term::symbol(":toolchain")),
            Term::Str("genesis 0.2.0".to_string()),
        );
        map.insert(
            TermOrdKey(Term::symbol(":entries")),
            Term::Vector(Vec::new()),
        );
        Term::Map(map)
    }

    #[test]
    fn version_is_required_and_explicit_legacy_is_supported() {
        let missing = EffectLog::from_term(&minimal_log(None, None)).unwrap_err();
        assert!(missing.to_string().contains("missing gclog :version"));

        for version in [GCLOG_LEGACY_VERSION, GCLOG_V3_VERSION] {
            assert_eq!(
                EffectLog::from_term(&minimal_log(Some(version), None))
                    .unwrap()
                    .version,
                version
            );
        }
    }

    #[test]
    fn future_version_is_rejected() {
        let error = EffectLog::from_term(&minimal_log(Some(GCLOG_CURRENT_VERSION + 1), None))
            .unwrap_err()
            .to_string();
        assert!(error.contains("unsupported gclog :version"), "{error}");
    }

    #[test]
    fn structural_version_requires_its_profile_and_rejects_mixed_headers() {
        let current = Some(GCLOG_CURRENT_VERSION);
        let profile = Some(RUNTIME_VALUE_HASH_PROFILE_ID);
        assert!(EffectLog::from_term(&minimal_log(current, None)).is_err());
        assert!(EffectLog::from_term(&minimal_log(current, Some("unknown"))).is_err());
        let structural = minimal_log(current, profile);
        assert_eq!(
            EffectLog::from_term(&structural).unwrap().to_term(),
            structural
        );

        for version in [GCLOG_LEGACY_VERSION, GCLOG_V3_VERSION] {
            assert!(EffectLog::from_term(&minimal_log(Some(version), profile)).is_err());
        }
        let archived_version = Some(GCLOG_V4_VERSION);
        assert!(EffectLog::from_term(&minimal_log(archived_version, profile)).is_err());
        let archived = minimal_log(archived_version, Some(RUNTIME_VALUE_HASH_V03_PROFILE_ID));
        assert_eq!(EffectLog::from_term(&archived).unwrap().to_term(), archived);
        assert!(runtime_hash_profile_for_log_version(GCLOG_LEGACY_VERSION).is_err());
    }
}
