#![cfg(all(test, target_arch = "x86_64", any(unix, windows)))]
use compiler::{native, CapSet, Services, Stop, Task, Trap};
use proptest::prelude::*;
use proptest::test_runner::FileFailurePersistence;
#[derive(Default)]
struct Sink(Vec<i64>);
impl Services for Sink {
    fn print(&mut self, v: i64) {
        self.0.push(v)
    }
    fn print_bool(&mut self, _: bool) {
        unreachable!()
    }
    fn ticks(&mut self) -> i64 {
        unreachable!()
    }
    fn draw(&mut self, _: common::VgaCell) {
        unreachable!()
    }
}
type Outcome = (Vec<i64>, Result<(), Trap>);
fn vm(p: &compiler::Program) -> Outcome {
    let mut host = Sink::default();
    let stop = Task::new(p, 1024)
        .run_slice(&mut host, 1024)
        .map(|s| assert_eq!(s, Stop::Finished))
        .map_err(|f| f.cause);
    (host.0, stop)
}
fn jit(p: &compiler::Program) -> Outcome {
    let code = native::compile(p).unwrap();
    let mut page = memmap2::MmapMut::map_anon(4096).unwrap();
    page.fill(0xcc);
    page[..code.bytes().len()].copy_from_slice(code.bytes());
    let page = page.make_exec().unwrap();
    let mut slots = [0i64; native::LOCALS];
    let mut out = native::Output {
        count: 0,
        values: [0; native::OUTPUTS],
    };
    type Entry = unsafe extern "sysv64" fn(*mut i64, *mut native::Output, u64) -> u32;
    // SAFETY: only the validated single-page SysV emitter supplies code. The sealed
    // mapping, locals and output buffer remain alive for the complete invocation.
    let status = unsafe {
        let entry: Entry = core::mem::transmute(page.as_ptr());
        entry(slots.as_mut_ptr(), &mut out, 1024)
    };
    let result = match status {
        0 => Ok(()),
        1 => Err(Trap::Overflow),
        2 => Err(Trap::OutOfGas),
        3 => Err(Trap::DivideByZero),
        4 => Err(Trap::Bounds),
        _ => panic!("unexpected native status {status}"),
    };
    (out.values[..out.count as usize].to_vec(), result)
}
fn expression() -> impl Strategy<Value = String> {
    let atom = prop_oneof![
        (-20i64..=20).prop_map(|v| v.to_string()),
        Just("9223372036854775807".into()),
        Just("(-9223372036854775807-1)".into()),
        Just("i".into())
    ];
    atom.prop_recursive(2, 12, 2, |inner| {
        (
            inner.clone(),
            prop::sample::select(vec!["+", "-", "*", "/", "%"]),
            inner,
        )
            .prop_map(|(a, op, b)| format!("({a} {op} {b})"))
    })
}
proptest! {
 #![proptest_config(ProptestConfig {
 cases: std::env::var("PROPTEST_CASES").map_or(768,|v|v.parse().expect("PROPTEST_CASES must be a number")),
 failure_persistence:Some(Box::new(FileFailurePersistence::Direct("proptest-regressions/diff_fuzz.txt"))),..ProptestConfig::default()})]
 #[test]
 fn equivalent(left in expression(),right in expression(),limit in 0..=5,threshold in -1..6,comparison in prop::sample::select(vec!["<","==",">="])) {
 let source=format!("fn main() {{let mut a=[1,2,3,4]; let mut i=0;while i<{limit} {{if i {comparison} {threshold} {{a[i]={left};}} else {{a[i]={right};}} kprint(a[i]);i=i+1;}} kprint(i);}}");
 let compile=|opt|compiler::compile_with_options(&source,CapSet::PRINT,opt).unwrap();
 let checked=compile(false);let optimized=compile(true);
 let expected=vm(&checked);
 prop_assert_eq!(&expected,&vm(&optimized),"{}",source);
 prop_assert_eq!(&expected,&jit(&optimized),"{}",source);
 }
}
