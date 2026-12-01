use crate::{syntax::Bin, verify::next_depth, vm::charge, Interval, Trap};

fn interval() -> Interval {
    let a = Interval {
        min: kani::any(),
        max: kani::any(),
    };
    kani::assume(a.min <= a.max);
    a
}
fn member(i: Interval) -> i64 {
    let x = kani::any();
    kani::assume(i.min <= x && x <= i.max);
    x
}
fn arithmetic(op: Bin) {
    let a = interval();
    let b = interval();
    let x = member(a);
    let y = member(b);
    let result = a.arithmetic(op, b);
    let exact = match op {
        Bin::Add => x.checked_add(y),
        Bin::Sub => x.checked_sub(y),
        Bin::Mul => x.checked_mul(y),
        _ => unreachable!(),
    };
    match exact {
        Some(n) => assert!(result.min <= n && n <= result.max),
        None => assert_eq!(result, Interval::TOP),
    }
}
#[kani::proof]
fn verify_interval_add_soundness() {
    arithmetic(Bin::Add)
}
#[kani::proof]
fn verify_interval_sub_soundness() {
    arithmetic(Bin::Sub)
}
#[kani::proof]
fn verify_interval_mul_soundness() {
    arithmetic(Bin::Mul)
}
#[kani::proof]
fn verify_bounds_elision_soundness() {
    let i = interval();
    let n: usize = kani::any();
    let x = member(i);
    if i.in_bounds(n) {
        assert!(x >= 0 && (x as usize) < n)
    }
}
#[kani::proof]
fn verify_gas_and_stack_invariants() {
    let g: u64 = kani::any();
    let b: u64 = kani::any();
    let (mut gas, mut budget) = (g, b);
    let ok = charge(&mut gas, &mut budget);
    if g == 0 {
        assert_eq!(ok, Err(Trap::OutOfGas))
    } else if b == 0 {
        assert_eq!(ok, Ok(false))
    } else {
        assert_eq!(ok, Ok(true))
    }
    if ok == Ok(true) {
        assert_eq!((gas, budget), (g - 1, b - 1))
    } else {
        assert_eq!((gas, budget), (g, b))
    }
    let (depth, pop, push): (usize, usize, usize) = kani::any();
    if let Some(next) = next_depth(depth, pop, push) {
        assert!(pop <= depth);
        assert_eq!(next, depth - pop + push);
        assert!(next <= crate::verify::STACK)
    }
}
