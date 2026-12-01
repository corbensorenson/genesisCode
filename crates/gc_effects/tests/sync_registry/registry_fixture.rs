#[derive(Debug, Default)]
struct RegistryState {
    store: BTreeMap<String, Vec<u8>>,
    refs: BTreeMap<String, String>,
    uploads: BTreeMap<String, UploadSession>,
    upload_started: u64,
    upload_chunk_calls: u64,
    upload_finished: u64,
}

#[derive(Debug, Clone)]
struct UploadSession {
    hash: String,
    size_bytes: u64,
    chunk_bytes: u64,
    chunks: BTreeMap<u64, Vec<u8>>,
}

#[derive(Debug)]
struct MemRegistry {
    st: Mutex<RegistryState>,
    required_bearer: Option<String>,
    required_basic: Option<(String, String)>,
    require_mtls: bool,
    auth_audit: Mutex<Vec<AuthAudit>>,
    max_chunk_bytes: u64,
    next_upload_id: AtomicU64,
}

#[derive(Debug, Clone, Default)]
struct AuthAudit {
    bearer_present: bool,
    basic_username: Option<String>,
    basic_password_present: bool,
    mtls_ca_present: bool,
    mtls_identity_present: bool,
}

fn hash_bytes_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

impl MemRegistry {
    fn new() -> Self {
        Self::new_with_max_chunk_bytes(4_194_304)
    }

    fn new_with_max_chunk_bytes(max_chunk_bytes: u64) -> Self {
        Self {
            st: Mutex::new(RegistryState::default()),
            required_bearer: None,
            required_basic: None,
            require_mtls: false,
            auth_audit: Mutex::new(Vec::new()),
            max_chunk_bytes,
            next_upload_id: AtomicU64::new(1),
        }
    }

    fn new_with_required_bearer(token: &str) -> Self {
        Self {
            st: Mutex::new(RegistryState::default()),
            required_bearer: Some(token.to_string()),
            required_basic: None,
            require_mtls: false,
            auth_audit: Mutex::new(Vec::new()),
            max_chunk_bytes: 4_194_304,
            next_upload_id: AtomicU64::new(1),
        }
    }

    fn new_with_required_basic(username: &str, password: &str) -> Self {
        Self {
            st: Mutex::new(RegistryState::default()),
            required_bearer: None,
            required_basic: Some((username.to_string(), password.to_string())),
            require_mtls: false,
            auth_audit: Mutex::new(Vec::new()),
            max_chunk_bytes: 4_194_304,
            next_upload_id: AtomicU64::new(1),
        }
    }

    fn new_with_required_mtls() -> Self {
        Self {
            st: Mutex::new(RegistryState::default()),
            required_bearer: None,
            required_basic: None,
            require_mtls: true,
            auth_audit: Mutex::new(Vec::new()),
            max_chunk_bytes: 4_194_304,
            next_upload_id: AtomicU64::new(1),
        }
    }

    fn put_artifact(&self, bytes: &[u8]) -> String {
        let hex = hash_bytes_hex(bytes);
        let mut g = self.st.lock().expect("lock");
        g.store.insert(hex.clone(), bytes.to_vec());
        hex
    }

    fn has(&self, hex: &str) -> bool {
        let g = self.st.lock().expect("lock");
        g.store.contains_key(hex)
    }

    fn ref_get(&self, name: &str) -> Option<String> {
        let g = self.st.lock().expect("lock");
        g.refs.get(name).cloned()
    }

    fn auth_audit(&self) -> Vec<AuthAudit> {
        self.auth_audit.lock().expect("lock").clone()
    }

    fn upload_counts(&self) -> (u64, u64, u64) {
        let g = self.st.lock().expect("lock");
        (g.upload_started, g.upload_chunk_calls, g.upload_finished)
    }
}

impl gc_registry::InProcRegistry for MemRegistry {
    fn authorize(
        &self,
        auth: &gc_registry::RegistryAuth,
    ) -> Result<(), gc_registry::RegistryError> {
        {
            let mut g = self.auth_audit.lock().expect("lock");
            g.push(AuthAudit {
                bearer_present: auth.bearer_token.is_some(),
                basic_username: auth.basic_username.clone(),
                basic_password_present: auth.basic_password.is_some(),
                mtls_ca_present: auth.mtls_ca_pem.is_some(),
                mtls_identity_present: auth.mtls_identity_pem.is_some(),
            });
        }
        if let Some(expected) = &self.required_bearer {
            match auth.bearer_token.as_deref() {
                Some(got) if got == expected => {}
                _ => {
                    return Err(gc_registry::RegistryError::Auth(
                        "missing or invalid bearer token".to_string(),
                    ));
                }
            }
        }
        if let Some((expected_user, expected_password)) = &self.required_basic {
            match (
                auth.basic_username.as_deref(),
                auth.basic_password.as_deref(),
            ) {
                (Some(user), Some(password))
                    if user == expected_user && password == expected_password => {}
                _ => {
                    return Err(gc_registry::RegistryError::Auth(
                        "missing or invalid basic auth credentials".to_string(),
                    ));
                }
            }
        }
        if self.require_mtls && (auth.mtls_ca_pem.is_none() || auth.mtls_identity_pem.is_none()) {
            return Err(gc_registry::RegistryError::Auth(
                "missing mTLS identity materials".to_string(),
            ));
        }
        Ok(())
    }

    fn ping(&self) -> Result<gc_registry::PingResp, gc_registry::RegistryError> {
        Ok(gc_registry::PingResp {
            ok: true,
            version: "0.1".to_string(),
            hash: "blake3-256".to_string(),
            max_chunk_bytes: Some(self.max_chunk_bytes),
        })
    }

    fn store_has(
        &self,
        hashes: &[String],
    ) -> Result<BTreeMap<String, bool>, gc_registry::RegistryError> {
        let g = self.st.lock().expect("lock");
        let mut out = BTreeMap::new();
        for h in hashes {
            out.insert(h.clone(), g.store.contains_key(h));
        }
        Ok(out)
    }

    fn store_get(&self, hash: &str) -> Result<Vec<u8>, gc_registry::RegistryError> {
        let g = self.st.lock().expect("lock");
        g.store
            .get(hash)
            .cloned()
            .ok_or_else(|| gc_registry::RegistryError::Http("store/get: status 404".to_string()))
    }

    fn store_put(&self, hash: &str, bytes: &[u8]) -> Result<(), gc_registry::RegistryError> {
        let got = hash_bytes_hex(bytes);
        if got != hash {
            return Err(gc_registry::RegistryError::Protocol(
                "store/put: hash mismatch".to_string(),
            ));
        }
        let mut g = self.st.lock().expect("lock");
        g.store.entry(hash.to_string()).or_insert(bytes.to_vec());
        Ok(())
    }

    fn store_upload_start(
        &self,
        hash: &str,
        size_bytes: u64,
    ) -> Result<gc_registry::StoreUploadStartResp, gc_registry::RegistryError> {
        let upload_id = format!("u_{}", self.next_upload_id.fetch_add(1, Ordering::Relaxed));
        let mut g = self.st.lock().expect("lock");
        g.uploads.insert(
            upload_id.clone(),
            UploadSession {
                hash: hash.to_string(),
                size_bytes,
                chunk_bytes: self.max_chunk_bytes,
                chunks: BTreeMap::new(),
            },
        );
        g.upload_started = g.upload_started.saturating_add(1);
        Ok(gc_registry::StoreUploadStartResp {
            upload_id,
            chunk_bytes: self.max_chunk_bytes,
        })
    }

    fn store_upload_chunk(
        &self,
        upload_id: &str,
        index: u64,
        bytes: &[u8],
    ) -> Result<gc_registry::StoreUploadChunkResp, gc_registry::RegistryError> {
        let mut g = self.st.lock().expect("lock");
        let session = g.uploads.get_mut(upload_id).ok_or_else(|| {
            gc_registry::RegistryError::Http("store/upload/chunk: status 404".to_string())
        })?;
        if bytes.len() as u64 > session.chunk_bytes {
            return Err(gc_registry::RegistryError::Protocol(
                "store/upload/chunk: chunk exceeds advertised chunk_bytes".to_string(),
            ));
        }
        session.chunks.insert(index, bytes.to_vec());
        g.upload_chunk_calls = g.upload_chunk_calls.saturating_add(1);
        Ok(gc_registry::StoreUploadChunkResp {
            ok: true,
            received: bytes.len() as u64,
        })
    }

    fn store_upload_finish(
        &self,
        upload_id: &str,
    ) -> Result<gc_registry::StoreUploadFinishResp, gc_registry::RegistryError> {
        let mut g = self.st.lock().expect("lock");
        let session = g.uploads.remove(upload_id).ok_or_else(|| {
            gc_registry::RegistryError::Http("store/upload/finish: status 404".to_string())
        })?;
        let mut keys: Vec<u64> = session.chunks.keys().copied().collect();
        keys.sort_unstable();
        for (i, k) in keys.iter().enumerate() {
            if *k != i as u64 {
                return Err(gc_registry::RegistryError::Protocol(
                    "store/upload/finish: missing chunk index".to_string(),
                ));
            }
        }
        let mut assembled = Vec::new();
        for i in 0..keys.len() as u64 {
            let chunk = session.chunks.get(&i).expect("chunk exists");
            assembled.extend_from_slice(chunk);
        }
        if assembled.len() as u64 != session.size_bytes {
            return Err(gc_registry::RegistryError::Protocol(
                "store/upload/finish: size mismatch".to_string(),
            ));
        }
        let got = hash_bytes_hex(&assembled);
        if got != session.hash {
            return Err(gc_registry::RegistryError::Protocol(
                "store/upload/finish: hash mismatch".to_string(),
            ));
        }
        g.store.entry(session.hash).or_insert(assembled);
        g.upload_finished = g.upload_finished.saturating_add(1);
        Ok(gc_registry::StoreUploadFinishResp { ok: true })
    }

    fn store_upload_status(
        &self,
        upload_id: &str,
    ) -> Result<gc_registry::StoreUploadStatusResp, gc_registry::RegistryError> {
        let g = self.st.lock().expect("lock");
        let session = g.uploads.get(upload_id).ok_or_else(|| {
            gc_registry::RegistryError::Http("store/upload/status: status 404".to_string())
        })?;
        let mut received_chunks: Vec<u64> = session.chunks.keys().copied().collect();
        received_chunks.sort_unstable();
        Ok(gc_registry::StoreUploadStatusResp { received_chunks })
    }

    fn refs_get(&self, name: &str) -> Result<Option<String>, gc_registry::RegistryError> {
        let g = self.st.lock().expect("lock");
        Ok(g.refs.get(name).cloned())
    }

    fn refs_list(
        &self,
        prefix: Option<&str>,
    ) -> Result<Vec<gc_registry::RefsListEntry>, gc_registry::RegistryError> {
        let g = self.st.lock().expect("lock");
        let mut out = Vec::new();
        for (name, hash) in &g.refs {
            if let Some(p) = prefix
                && !name.starts_with(p)
            {
                continue;
            }
            out.push(gc_registry::RefsListEntry {
                name: name.clone(),
                hash: Some(hash.clone()),
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    fn refs_set(
        &self,
        req: &gc_registry::RefsSetReq<'_>,
    ) -> Result<gc_registry::RefsSetResp, gc_registry::RegistryError> {
        // Server-side policy gating (minimal but real):
        // - policy artifact must exist and parse
        // - ref must match a policy class and not be frozen
        // - commit must exist and satisfy required obligations
        // - evidence artifacts referenced by commit must exist and parse as evidence
        // - commit pointers (base/patch/result) must exist
        let g = self.st.lock().expect("lock");

        let pol_bytes = g.store.get(req.policy).ok_or_else(|| {
            gc_registry::RegistryError::Protocol("refs/set: policy not found".to_string())
        })?;
        let pol_s = String::from_utf8(pol_bytes.clone()).map_err(|_| {
            gc_registry::RegistryError::Protocol("refs/set: bad policy utf8".to_string())
        })?;
        let pol_term = parse_term(&pol_s).map_err(|e| {
            gc_registry::RegistryError::Protocol(format!("refs/set: bad policy term: {e}"))
        })?;
        let pol = gc_vcs::Policy::from_term(&pol_term).map_err(|e| {
            gc_registry::RegistryError::Protocol(format!("refs/set: bad policy schema: {e}"))
        })?;

        if pol.is_frozen_ref(req.name) {
            return Err(gc_registry::RegistryError::Protocol(
                "refs/set: ref frozen".to_string(),
            ));
        }
        let class = pol.class_for_ref(req.name).ok_or_else(|| {
            gc_registry::RegistryError::Protocol("refs/set: no matching policy class".to_string())
        })?;

        let commit_bytes = g.store.get(req.hash).ok_or_else(|| {
            gc_registry::RegistryError::Protocol("refs/set: commit not found".to_string())
        })?;
        let commit_s = String::from_utf8(commit_bytes.clone()).map_err(|_| {
            gc_registry::RegistryError::Protocol("refs/set: bad commit utf8".to_string())
        })?;
        let commit_term = parse_term(&commit_s).map_err(|e| {
            gc_registry::RegistryError::Protocol(format!("refs/set: bad commit term: {e}"))
        })?;
        let commit = gc_vcs::Commit::from_term(&commit_term).map_err(|e| {
            gc_registry::RegistryError::Protocol(format!("refs/set: bad commit schema: {e}"))
        })?;

        if let Some(b) = commit.base.as_ref()
            && !g.store.contains_key(b)
        {
            return Err(gc_registry::RegistryError::Protocol(
                "refs/set: commit base missing".to_string(),
            ));
        }
        if !g.store.contains_key(&commit.patch) {
            return Err(gc_registry::RegistryError::Protocol(
                "refs/set: commit patch missing".to_string(),
            ));
        }
        if !g.store.contains_key(&commit.result) {
            return Err(gc_registry::RegistryError::Protocol(
                "refs/set: commit result snapshot missing".to_string(),
            ));
        }

        for req_ob in &class.required_obligations {
            if !commit.obligations.iter().any(|o| o == req_ob) {
                return Err(gc_registry::RegistryError::Protocol(
                    "refs/set: missing obligation".to_string(),
                ));
            }
        }
        if !class.required_obligations.is_empty() && commit.evidence.is_empty() {
            return Err(gc_registry::RegistryError::Protocol(
                "refs/set: missing evidence".to_string(),
            ));
        }
        let mut evidence_kinds: std::collections::BTreeSet<String> =
            std::collections::BTreeSet::new();
        for ev_h in &commit.evidence {
            let ev_bytes = g.store.get(ev_h).ok_or_else(|| {
                gc_registry::RegistryError::Protocol("refs/set: evidence not found".to_string())
            })?;
            let ev_s = String::from_utf8(ev_bytes.clone()).map_err(|_| {
                gc_registry::RegistryError::Protocol("refs/set: evidence utf8".to_string())
            })?;
            let ev_t = parse_term(&ev_s).map_err(|e| {
                gc_registry::RegistryError::Protocol(format!("refs/set: bad evidence term: {e}"))
            })?;
            let ev = gc_vcs::Evidence::from_term(&ev_t).map_err(|e| {
                gc_registry::RegistryError::Protocol(format!("refs/set: bad evidence schema: {e}"))
            })?;
            evidence_kinds.insert(gc_vcs::PolicyClass::normalize_evidence_kind(&ev.kind));
        }
        let missing_kinds =
            class.missing_required_evidence_kinds(&commit.obligations, &evidence_kinds);
        if !missing_kinds.is_empty() {
            return Err(gc_registry::RegistryError::Protocol(
                "refs/set: missing evidence kinds".to_string(),
            ));
        }

        drop(g);

        let mut g = self.st.lock().expect("lock");
        let cur = g.refs.get(req.name).cloned();
        if let Some(exp) = req.expected_old
            && cur.as_deref() != Some(exp)
        {
            return Err(gc_registry::RegistryError::Http(
                "refs/set: status 409".to_string(),
            ));
        }
        g.refs.insert(req.name.to_string(), req.hash.to_string());

        Ok(gc_registry::RefsSetResp {
            ok: true,
            name: req.name.to_string(),
            hash: req.hash.to_string(),
        })
    }
}
