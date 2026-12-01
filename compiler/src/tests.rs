use super::*;

#[test]
fn native_lowering_is_bounded_and_requires_supported_verified_bytecode() {
    let p = compile_with_caps(
        include_str!("../../kernel/demos/native_sum.vlang"),
        CapSet::PRINT,
    )
    .unwrap();
    let native = crate::native::compile(&p).unwrap();
    assert!((1..=4096).contains(&native.bytes().len()));
    for body in ["let a=[1,2]; kprint(a[0]);", "kprint(1/1);"] {
        assert!(crate::native::compile(&main_body(body).unwrap()).is_ok());
    }
    for body in ["let a=[1,2]; let b=a; kprint(b[0]);", "kyield();"] {
        let p = main_body(body).unwrap();
        assert!(crate::native::compile(&p).is_err());
    }
    let p = main_body(&"kprint(0);".repeat(180)).unwrap();
    assert!(matches!(
        crate::native::compile(&p),
        Err("native program exceeds one page")
    ));
}

#[test]
fn bounds_demo_emits_only_proven_operations_and_preserves_results() {
    let s = include_str!("../../kernel/demos/bounds_bench.vlang");
    for opt in [true, false] {
        let p = compile_with_options(s, CapSet::PRINT, opt).unwrap();
        assert_eq!(p.bounds.total_accesses, 2);
        assert_eq!(p.bounds.checks_eliminated, if opt { 2 } else { 0 });
        let ops = p.instructions("main").unwrap();
        assert_eq!(
            ops.iter()
                .filter(|(_, op)| matches!(op, Op::CheckBounds(_)))
                .count(),
            if opt { 0 } else { 2 }
        );
        assert_eq!(
            ops.iter()
                .filter(|(_, op)| matches!(op, Op::StoreArrUnchecked(_) | Op::LoadArrUnchecked))
                .count(),
            if opt { 2 } else { 0 }
        );
        for detail in &p.bounds.details {
            assert_eq!(detail.interval, Interval { min: 0, max: 15 });
        }
        let mut h = Host::default();
        assert_eq!(
            Task::new(&p, 100).run_slice(&mut h, 100),
            Ok(Stop::Finished)
        );
        assert_eq!(h.ints, [136]);
    }
}

#[test]
fn unknown_negative_overflow_and_loop_exit_keep_guards() {
    for (body, trap) in [
        ("let a=[1];let i=-1;a[i];", Trap::Bounds),
        (
            "let a=[1];let i=9223372036854775807;a[i+1];",
            Trap::Overflow,
        ),
        (
            "let a=[1];let mut i=0;if kticks()>0{i=2;}a[i];",
            Trap::Bounds,
        ),
        ("let a=[1];let mut i=0;while i<1{i=i+1;}a[i];", Trap::Bounds),
        (
            "let a=[1,2];let mut i=-1;while i<2{a[i];i=i+1;}",
            Trap::Bounds,
        ),
        (
            "let a=[0];let mut i=0;let mut j=0;while j<1{while i<2{i=i+1;}j=j+1;}a[i];",
            Trap::Bounds,
        ),
    ] {
        for opt in [false, true] {
            let p =
                compile_with_options(&format!("fn main(){{{body}}}"), CapSet::ALL, opt).unwrap();
            assert_eq!(p.bounds.checks_retained, 1, "{body}");
            assert_eq!(
                Task::new(&p, 100)
                    .run_slice(&mut Host::default(), 100)
                    .unwrap_err()
                    .cause,
                trap
            );
        }
    }
    let p = compile(include_str!("../../kernel/demos/bounds_trap.vlang")).unwrap();
    assert_eq!(p.bounds.checks_retained, 1);
    assert_eq!(
        Task::new(&p, 100)
            .run_slice(&mut Host::default(), 100)
            .unwrap_err()
            .cause,
        Trap::Bounds
    );
}

#[test]
fn checked_and_optimized_paths_agree_across_branch_and_loop_boundaries() {
    // j changes through a loop-carried dependency. The initial value of j cannot
    // justify an unchecked access on later iterations.
    for initial in [-3, -1, 0, 1, 3, 4, i64::MAX] {
        for step in [-1, 0, 1, 3] {
            let source = format!(
                "fn main(){{
                let mut a=[10,11,12,13]; let mut j={initial}; let mut k=0;
                while k<4 {{
                    if j>=0 && j<4 {{a[j]=k; kprint(a[j]);}}
                    j=j+{step}; k=k+1;
                }}
                kprint(a[j]);
            }}"
            );
            let execute = |opt| {
                let p = compile_with_options(&source, CapSet::PRINT, opt).unwrap();
                let mut h = Host::default();
                let stop = Task::new(&p, 100).run_slice(&mut h, 100);
                (stop, h.ints)
            };
            assert_eq!(
                execute(true),
                execute(false),
                "initial={initial}, step={step}"
            );
        }
    }
}

#[test]
fn branch_narrowing_and_interval_arithmetic_are_sound() {
    let script="fn f(i:i64)->i64{let a=[1,2,3,4,5,6];if 0<=i && i<3{return a[5-i*2];}return 0;} fn main(){kprint(f(-1));kprint(f(0));kprint(f(2));kprint(f(3));}";
    let p = compile(script).unwrap();
    assert_eq!(p.bounds.details[0].interval, Interval { min: 1, max: 5 });
    assert_eq!(p.bounds.checks_eliminated, 1);
    let mut h = Host::default();
    assert_eq!(
        Task::new(&p, 100).run_slice(&mut h, 100),
        Ok(Stop::Finished)
    );
    assert_eq!(h.ints, [0, 6, 2, 0]);
}

#[test]
fn capability_names_round_trip_and_invalid_lists_fail() {
    let flags = [CapSet::PRINT, CapSet::TIMER, CapSet::VGA, CapSet::SCHED];
    for mask in 0..16 {
        let mut caps = CapSet::NONE;
        for (i, flag) in flags.iter().enumerate() {
            if mask & (1 << i) != 0 {
                caps = caps.union(*flag);
            }
        }
        assert_eq!(
            CapSet::from_str_list(&format!("{}", caps.display_names())),
            Ok(caps)
        );
    }
    assert_eq!(CapSet::from_str_list("all"), Ok(CapSet::ALL));
    for invalid in ["", "root", "print,", ",timer", "none,vga", "all,sched"] {
        assert!(CapSet::from_str_list(invalid).is_err());
    }
}

#[test]
fn every_syscall_requires_its_capability_even_inside_an_unused_helper() {
    for (call, primitive, cap) in [
        ("kprint(0)", Syscall::Print, CapSet::PRINT),
        ("kprint_bool(true)", Syscall::PrintBool, CapSet::PRINT),
        ("kticks()", Syscall::Ticks, CapSet::TIMER),
        ("kyield()", Syscall::Yield, CapSet::SCHED),
        ("kdraw(0,0,1)", Syscall::Draw, CapSet::VGA),
    ] {
        let source = format!("fn main(){{}}\nfn helper(){{\n  {call};\n}}");
        let err = compile_with_caps(&source, CapSet::NONE).unwrap_err();
        assert_eq!(
            err.kind,
            DiagnosticKind::CapabilityDenied {
                primitive,
                required_cap: cap,
                granted_caps: CapSet::NONE,
                span: Span { line: 3, column: 3 },
            }
        );
        let minimal = compile_with_caps(&source, cap).unwrap();
        let full = compile_with_caps(&source, CapSet::ALL).unwrap();
        assert_eq!(minimal.instructions("helper"), full.instructions("helper"));
    }
}

#[test]
fn combined_caps_are_checked_at_each_call() {
    let src = include_str!("../../kernel/demos/cap_vga.vlang");
    let default = CapSet::PRINT.union(CapSet::TIMER);
    assert!(matches!(compile_with_caps(src, default).unwrap_err().kind,
        DiagnosticKind::CapabilityDenied { primitive: Syscall::Draw, granted_caps, .. } if granted_caps == default));
    assert!(matches!(
        compile_with_caps(src, CapSet::VGA).unwrap_err().kind,
        DiagnosticKind::CapabilityDenied {
            primitive: Syscall::Print,
            ..
        }
    ));
    assert!(compile_with_caps(src, CapSet::PRINT.union(CapSet::VGA)).is_ok());
    assert!(compile_with_caps("fn main(){let x = 1;}", CapSet::NONE).is_ok());
}
use alloc::{format, string::String, vec, vec::Vec};
#[derive(Default)]
struct Host {
    ints: Vec<i64>,
    bools: Vec<bool>,
    pixels: Vec<(u8, u8, u8)>,
}
impl Services for Host {
    fn print(&mut self, n: i64) {
        self.ints.push(n)
    }
    fn print_bool(&mut self, b: bool) {
        self.bools.push(b)
    }
    fn ticks(&mut self) -> i64 {
        42
    }
    fn draw(&mut self, cell: common::VgaCell) {
        self.pixels.push(cell.coordinates())
    }
}
fn main_body(body: &str) -> Result<Program, Diagnostic> {
    compile(&format!("fn main() {{ {body} }}"))
}
fn run(body: &str) -> Result<Host, Fault> {
    let p = main_body(body).unwrap();
    let mut h = Host::default();
    assert_eq!(Task::new(&p, 1000).run_slice(&mut h, 1000)?, Stop::Finished);
    Ok(h)
}
fn rejects(body: &str, reason: &str) {
    let err = main_body(body).unwrap_err();
    assert!(err.message.contains(reason), "{err:?}");
}

#[test]
fn invalid_vga_arguments_trap_before_dispatch() {
    for body in [
        "kdraw(-1,0,1);",
        "kdraw(80,0,1);",
        "kdraw(0,25,1);",
        "kdraw(0,0,256);",
    ] {
        let p = main_body(body).unwrap();
        let mut host = Host::default();
        assert_eq!(
            Task::new(&p, 1).run_slice(&mut host, 1).unwrap_err().cause,
            Trap::Bounds
        );
        assert!(host.pixels.is_empty());
    }
    assert_eq!(run("kdraw(79,24,255);").unwrap().pixels, [(79, 24, 255)]);
}

#[test]
fn tokens_and_diagnostics_have_locations() {
    let t = syntax::lex("// comment\r\n  let x=1;").unwrap();
    assert_eq!(t[0].at, Span { line: 2, column: 3 });
    assert_eq!(
        syntax::lex("\n @").unwrap_err().at,
        Span { line: 2, column: 2 }
    );
    assert_eq!(
        compile("fn main() {\n  let x: bool = 1;\n}")
            .unwrap_err()
            .at,
        Span { line: 2, column: 3 }
    );
    for s in [
        "fn main(){",
        "fn main(){print(;}",
        "fn main(){let x=[1,];}",
        "fn main(){let x=true & false;}",
    ] {
        assert!(compile(s).is_err())
    }
}

#[test]
fn iterative_fibonacci_and_forward_function_call() {
    let p = compile(
        "fn main(){kprint(3+fib(10));} fn fib(n:i64)->i64 {
        let mut a=0; let mut b=1; let mut i=0;
        while i<n {let next=a+b; a=b;b=next;i=i+1;} return a; }",
    )
    .unwrap();
    let mut h = Host::default();
    assert_eq!(
        Task::new(&p, 100).run_slice(&mut h, 100),
        Ok(Stop::Finished)
    );
    assert_eq!(h.ints, [58]);
    let ops = p.instructions("fib").unwrap();
    assert!(ops
        .windows(2)
        .any(|pair| matches!((pair[0].1, pair[1].1), (Op::ConsumeGas, Op::Jump(_)))));
    for (_, ops) in ["main", "fib"]
        .iter()
        .map(|n| (n, p.instructions(n).unwrap()))
    {
        for (i, (_, op)) in ops.iter().enumerate() {
            if matches!(op, Op::Sys(_) | Op::Call(_)) {
                assert!(matches!(ops[i - 1].1, Op::ConsumeGas));
            }
        }
    }
}

#[test]
fn syscall_types_and_argument_order() {
    let h = run("kdraw(1,2,kticks());kprint_bool(!false);").unwrap();
    assert_eq!(h.pixels, [(1, 2, 42)]);
    assert_eq!(h.bools, [true]);
    for b in [
        "kprint(true);",
        "kprint_bool(1);",
        "kticks(1);",
        "kdraw(1,2,false);",
        "let a=kyield();",
        "if 1 {}",
        "print(1);",
    ] {
        assert!(main_body(b).is_err(), "{b}");
    }
}

#[test]
fn definite_assignment_merges_reachable_paths() {
    assert_eq!(
        run("let x:i64;if true{x=1;}else{x=2;} kprint(x);")
            .unwrap()
            .ints,
        [1]
    );
    rejects("let x:i64;if false{x=1;}kprint(x);", "uninitialized");
    rejects("let x:i64;if true{x=1;}x=2;", "immutable");
    rejects("let mut x:i64;while false{x=1;}kprint(x);", "uninitialized");
    rejects("let x:i64;while true{x=1;}", "immutable");
    assert!(main_body("let x:i64;if false{return;}else{x=9;}kprint(x);").is_ok());
    rejects("let x=1;x=2;", "immutable");
    rejects("if true{let x=1;}kprint(x);", "unknown variable");
}

#[test]
fn arrays_copy_and_guard_dynamic_reads_and_writes() {
    let h =
        run("let mut a:[i64;3]=[3,4,5];let b=a;let i=1;a[i]=8;kprint(b[i]);kprint(a[i]);").unwrap();
    assert_eq!(h.ints, [4, 8]);
    rejects("let a=[1,2];kprint(a[1+1]);", "constant index");
    rejects("let mut a=[1];a[-1]=3;", "constant index");
    rejects("let a=[1];a[0]=2;", "mutable array");
    rejects("let a=[true];", "expected I64");
    for body in [
        "let a=[1];let i=-1;kprint(a[i]);",
        "let mut a=[1];let i=1;a[i]=0;",
    ] {
        let p = main_body(body).unwrap();
        assert!(p
            .instructions("main")
            .unwrap()
            .iter()
            .any(|s| matches!(s.1, Op::CheckBounds(1))));
        assert_eq!(run(body).err().unwrap().cause, Trap::Bounds);
    }
}

#[test]
fn arithmetic_is_checked_and_logical_operators_short_circuit() {
    let h=run("kprint(2+3*4-9%5);kprint(-9223372036854775808);kprint_bool(true || 1/0>0);kprint_bool(false && 1/0>0);").unwrap();
    assert_eq!(h.ints, [10, i64::MIN]);
    assert_eq!(h.bools, [true, false]);
    for (body, fault) in [
        ("1/0;", Trap::DivideByZero),
        ("1%0;", Trap::DivideByZero),
        ("9223372036854775807+1;", Trap::Overflow),
        ("-9223372036854775808 / -1;", Trap::Overflow),
    ] {
        assert_eq!(run(body).err().unwrap().cause, fault);
    }
}

#[test]
fn gas_and_yield_resume_without_repeating_side_effects() {
    let p = main_body("kprint(1);kyield();kprint(2);while true{}").unwrap();
    let mut t = Task::new(&p, 5);
    let mut h = Host::default();
    assert_eq!(t.run_slice(&mut h, 1), Ok(Stop::SliceExpired));
    assert_eq!(t.remaining_gas(), 4);
    assert_eq!(t.run_slice(&mut h, 1), Ok(Stop::Yielded));
    assert_eq!(t.run_slice(&mut h, 2), Ok(Stop::SliceExpired));
    let f = t.run_slice(&mut h, 2).unwrap_err();
    assert_eq!(f.cause, Trap::OutOfGas);
    assert_eq!(t.run_slice(&mut h, 100), Err(f));
    assert_eq!(h.ints, [1, 2]);
}

#[test]
fn tasks_own_independent_frames_and_stacks() {
    let p = main_body("let x=kticks();kyield();kprint(x+1);").unwrap();
    let (mut a, mut b) = (Task::new(&p, 3), Task::new(&p, 1));
    let mut h = Host::default();
    assert_eq!(a.run_slice(&mut h, 3), Ok(Stop::Yielded));
    assert_eq!(b.run_slice(&mut h, 3).unwrap_err().cause, Trap::OutOfGas);
    assert_eq!(a.run_slice(&mut h, 1), Ok(Stop::Finished));
    assert_eq!(a.run_slice(&mut h, 1), Ok(Stop::Finished));
    assert_eq!(h.ints, [43]);
}

#[test]
fn function_and_stack_limits_are_static() {
    for script in [
        "fn main(){ main(); }",
        "fn main(){} fn x()->i64{if false{return 1;}}",
        "fn main(n:i64){}",
        "fn main(){} fn main(){}",
        "fn main(){return 1;}",
        "fn kprint(){} fn main(){}",
        "fn f(x:void){} fn main(){}",
    ] {
        assert!(compile(script).is_err(), "{script}");
    }
    let mut s = String::from("fn main(){f0();}");
    for i in 0..17 {
        s.push_str(&format!("fn f{i}(){{f{}();}}", i + 1));
    }
    s.push_str("fn f17(){}");
    assert!(compile(&s).unwrap_err().message.contains("stack limit"));
    let array = vec!["1"; 129].join(",");
    rejects(&format!("let a=[{array}];"), "operand stack limit");
    rejects(
        &format!("{}1{};", "(".repeat(40), ")".repeat(40)),
        "nesting limit",
    );
}

#[test]
fn shared_program_survives_cache_eviction_and_releases_task_arrays_on_fault() {
    use alloc::rc::Rc;
    let program = Rc::new(main_body("let a=[3,4,5]; kyield(); kprint(a[0]/0);").unwrap());
    let mut task = Task::new(Rc::clone(&program), 10);
    drop(program);
    let mut host = Host::default();
    assert_eq!(task.run_slice(&mut host, 10), Ok(Stop::Yielded));
    let retained = task.allocated_bytes();
    assert!(retained >= 3 * core::mem::size_of::<i64>());
    assert_eq!(
        task.run_slice(&mut host, 10).unwrap_err().cause,
        Trap::DivideByZero
    );
    assert_eq!(task.allocated_bytes(), 0);
    assert!(task.released_bytes() >= retained);
}

#[test]
fn typed_arrays_and_bools_cross_call_frames() {
    let p = compile(
        "fn select(a:[i64;2],b:bool)->[i64;2]{if b{return a;}return [0,0];}
        fn main(){kprint(select([9,7],2!=3)[1]);}",
    )
    .unwrap();
    let mut h = Host::default();
    assert_eq!(Task::new(&p, 2).run_slice(&mut h, 2), Ok(Stop::Finished));
    assert_eq!(h.ints, [7]);
}
