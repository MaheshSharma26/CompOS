use super::*;
#[kani::proof]
fn verify_capset_lattice() {
    let (a, b, c) = (
        CapSet(kani::any()),
        CapSet(kani::any()),
        CapSet(kani::any()),
    );
    assert_eq!(a.union(b), b.union(a));
    assert_eq!(a.union(b).union(c), a.union(b.union(c)));
    assert_eq!(a.union(a), a);
    assert_eq!(a.contains(b), b.0 & !a.0 == 0);
    for primitive in Syscall::ALL {
        let cap = primitive.required_cap();
        assert!(!CapSet::NONE.contains(cap) && CapSet::ALL.contains(cap));
    }
}
