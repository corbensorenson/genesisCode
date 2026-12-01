use std::collections::BTreeSet;

use super::{Action, Env, KernelError, KernelErrorKind, Term, ValueEncoder, storage_error};
use crate::compiled::CompiledLexicalEnv;
use crate::fallible_alloc::clone_str;

fn unavailable_scope() -> KernelError {
    KernelError::new(
        KernelErrorKind::Internal,
        "runtime hash scope is already borrowed",
    )
}

impl ValueEncoder {
    pub(super) fn closure(
        &mut self,
        param: &str,
        body: &Term,
        external: &Env,
        lexical: Option<&CompiledLexicalEnv>,
        free_names: &BTreeSet<String>,
    ) -> Result<(), KernelError> {
        self.write(&[3])?;
        self.name(param)?;
        let body = self.term(body)?;
        self.write(&body)?;
        self.count(free_names.len())?;
        let first = self.pending.len();
        for name in free_names {
            self.capture(name, external, lexical)?;
        }
        self.pending[first..].reverse();
        Ok(())
    }

    fn capture(
        &mut self,
        name: &str,
        external: &Env,
        lexical: Option<&CompiledLexicalEnv>,
    ) -> Result<(), KernelError> {
        let mut prefix = self.name_prefix(name)?;
        if let Some(value) = lexical.and_then(|env| env.named_binding(name)) {
            self.prefix(&mut prefix, &[1])?;
            return self.schedule_value(value, prefix);
        }

        let mut frame = external;
        let mut live = false;
        let mut traversed = 0usize;
        loop {
            self.check_pending(traversed.saturating_add(1))?;
            live |= frame.is_module_scope() || frame.0.parent.is_none();
            let bindings = frame
                .0
                .binds
                .try_borrow()
                .map_err(|_| unavailable_scope())?;
            if let Some(value) = bindings.get(name) {
                if live {
                    let name = clone_str(name, "runtime value hash live binding name")?;
                    return self.push(prefix, Action::LiveBinding(frame.clone(), name));
                }
                self.prefix(&mut prefix, &[1])?;
                return self.schedule_value(value, prefix);
            }
            let Some(parent) = &frame.0.parent else {
                return self.push(prefix, Action::UnboundCapture);
            };
            frame = parent;
            traversed += 1;
        }
    }

    pub(super) fn live_binding(&mut self, env: &Env, name: &str) -> Result<(), KernelError> {
        self.node()?;
        let bindings = env.0.binds.try_borrow().map_err(|_| unavailable_scope())?;
        let (stored_name, value) = bindings.get_key_value(name).ok_or_else(|| {
            KernelError::new(
                KernelErrorKind::Internal,
                "runtime hash live binding disappeared",
            )
        })?;
        // Only an ordinal on the active logical path is emitted. The frame and key
        // pointers identify the live cell locally while the input graph stays borrowed.
        let key = (env.0.identity_ptr(), stored_name.as_ptr());
        if let Some(ancestor) = self.active_bindings.get(&key).copied() {
            self.write(&[2, 0])?;
            return self.count(ancestor);
        }

        self.active_bindings
            .try_reserve(1)
            .map_err(|_| storage_error())?;
        self.active_bindings.insert(key, self.active_bindings.len());
        self.write(&[2, 1])?;
        self.push(Vec::new(), Action::ExitBinding(key))?;
        self.schedule_value(value, Vec::new())
    }
}
