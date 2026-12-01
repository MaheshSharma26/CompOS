use common::Op;
use hal::native::lower;

fn accepted(ops: &[Op]) -> bool {
    let located: Vec<_> = ops.iter().map(|&op| ((), op)).collect();
    lower(&located).is_ok()
}

#[test]
fn rejects_invalid_machine_stack_even_without_the_language_verifier() {
    assert!(!accepted(&[Op::Drop, Op::Return]));
    assert!(!accepted(&[Op::Int(1), Op::Return]));
    assert!(!accepted(&[
        Op::Bool(true),
        Op::JumpFalse(3),
        Op::Int(2),
        Op::Return
    ]));
    assert!(!accepted(&[Op::Load(128), Op::Drop, Op::Return]));
    assert!(!accepted(&[Op::Int(1); 129]));
}

#[test]
fn checks_branch_targets_and_metered_back_edges() {
    assert!(!accepted(&[Op::Jump(10)]));
    assert!(!accepted(&[Op::Jump(0)]));
    assert!(!accepted(&[Op::Jump(2), Op::ConsumeGas, Op::Jump(0)]));
    assert!(accepted(&[Op::ConsumeGas, Op::Jump(0)]));
}
