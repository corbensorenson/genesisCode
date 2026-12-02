use super::{Action, Contract, KernelError, ValueEncoder};

impl ValueEncoder {
    pub(super) fn contract(&mut self, contract: &Contract) -> Result<(), KernelError> {
        self.write(&[7, u8::from(contract.proto.is_some())])?;
        self.write(&contract.shape_id)?;
        self.write(&contract.contract_id)?;
        self.count(contract.overrides.len())?;
        let first = self.pending.len();
        self.schedule_value(&contract.handler, Vec::new())?;
        self.schedule_value(&contract.meta, Vec::new())?;
        if let Some(proto) = &contract.proto {
            self.node()?;
            self.push(Vec::new(), Action::Contract(proto.clone()))?;
        }
        for (name, value) in &contract.overrides {
            let prefix = self.name_prefix(name)?;
            self.schedule_value(value, prefix)?;
        }
        self.pending[first..].reverse();
        Ok(())
    }
}
