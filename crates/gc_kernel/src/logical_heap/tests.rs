use std::sync::Arc;

use num_bigint::BigInt;

use super::*;
use crate::ValueVector;

#[test]
fn logical_term_and_constructor_units_are_exact() {
    assert_eq!(logical_term_units(&Term::Nil), 1);
    assert_eq!(logical_term_units(&Term::Int(BigInt::from(1))), 2);
    assert_eq!(
        logical_term_units(&Term::Pair(Box::new(Term::Nil), Box::new(Term::Bool(true)))),
        5
    );

    let ledger = Arc::new(AllocationLedger::new());
    ledger.set_limit(Some(u64::MAX));
    assert_eq!(ledger.limit(), Some(u64::MAX));
    {
        let _guard = ActiveAllocationGuard::enter(ledger.clone());
        let nil = Value::data(Term::Nil);
        let _vector = Value::vector(ValueVector::from_iter([nil]));
        let _integer = Value::int(1);
    }
    assert_eq!(ledger.observed(), 6);
}

#[test]
fn logical_integer_units_match_signed_byte_widths() {
    for value in (-4096..=4096).map(BigInt::from) {
        let encoded_bytes = value.to_signed_bytes_le().len() as u64;
        assert_eq!(logical_term_units(&Term::Int(value)), 1 + encoded_bytes);
    }
    for bits in [7usize, 15, 31, 63, 127, 255, 511] {
        let magnitude = BigInt::from(1) << bits;
        for delta in -1_i32..=1 {
            for value in [&magnitude + delta, -&magnitude + delta] {
                let encoded_bytes = value.to_signed_bytes_le().len() as u64;
                assert_eq!(logical_term_units(&Term::Int(value)), 1 + encoded_bytes);
            }
        }
    }
}

#[test]
fn live_units_are_alias_representation_independent() {
    let item = Value::data(Term::Nil);
    let shared = Value::vector(ValueVector::from_iter([item.clone(), item]));
    let copied = Value::vector(ValueVector::from_iter([
        Value::data(Term::Nil),
        Value::data(Term::Nil),
    ]));
    assert_eq!(logical_live_units(&[&shared], &[]), 10);
    assert_eq!(
        logical_live_units(&[&shared], &[]),
        logical_live_units(&[&copied], &[])
    );
}

#[test]
fn live_units_terminate_on_recursive_environment_cycles() {
    let mut env = Env::empty();
    let closure = Value::closure("x".to_string(), Term::symbol("x"), env.clone());
    env.set_local("f", closure.clone());
    assert_eq!(logical_live_units(&[&closure], &[]), 11);
    drop(closure);
    drop(env);
    crate::cycle::collect_cycles();
}
