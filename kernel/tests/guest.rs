#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]
#![cfg_attr(target_os = "none", feature(custom_test_frameworks))]
#![cfg_attr(target_os = "none", test_runner(guest::run))]
#![cfg_attr(target_os = "none", reexport_test_harness_main = "test_main")]
#![forbid(unsafe_code)]
#[cfg(target_os = "none")]
mod guest {
    use common::{CapSet, Services, VgaCell};
    use compiler::{DiagnosticKind, Stop, Task, Trap};
    use hal::{
        jit, log, memory,
        qemu::{exit_qemu, QemuExitCode},
    };
    hal::entry!(start);
    fn start() -> ! {
        super::test_main();
        exit_qemu(QemuExitCode::Success)
    }
    pub trait Case {
        fn check(&self);
    }
    impl<T: Fn()> Case for T {
        fn check(&self) {
            log!("{} ... ", core::any::type_name::<T>());
            self();
            log!("[ok]\n");
        }
    }
    pub fn run(cases: &[&dyn Case]) {
        assert_eq!(cases.len(), 4);
        for c in cases {
            c.check();
        }
    }
    struct Host(Option<i64>);
    impl Services for Host {
        fn print(&mut self, v: i64) {
            self.0 = Some(v)
        }
        fn print_bool(&mut self, _: bool) {}
        fn ticks(&mut self) -> i64 {
            0
        }
        fn draw(&mut self, _: VgaCell) {}
    }
    #[test_case]
    fn test_heap_and_reclamation() {
        let before = memory::usage().0;
        {
            let program = compiler::compile(include_str!("../demos/divzero.vlang")).unwrap();
            let mut task = Task::new(&program, 1024);
            assert!(task.allocated_bytes() > 0);
            assert_eq!(
                task.run_slice(&mut Host(None), 1024).unwrap_err().cause,
                Trap::DivideByZero
            );
            assert_eq!(task.allocated_bytes(), 0);
            assert!(task.released_bytes() > 0);
        }
        assert_eq!(memory::usage().0, before);
    }
    #[test_case]
    fn test_capability_enforcement() {
        let src = include_str!("../demos/cap_vga.vlang");
        assert!(matches!(
            compiler::compile_with_caps(src, CapSet::PRINT.union(CapSet::TIMER))
                .unwrap_err()
                .kind,
            DiagnosticKind::CapabilityDenied {
                required_cap: CapSet::VGA,
                ..
            }
        ));
        compiler::compile_with_caps(src, CapSet::VGA.union(CapSet::PRINT)).unwrap();
    }
    #[test_case]
    fn test_bounds_elision_and_trap() {
        let program = compiler::compile(include_str!("../demos/bounds_bench.vlang")).unwrap();
        assert_eq!(
            (
                program.bounds.total_accesses,
                program.bounds.checks_eliminated
            ),
            (2, 2)
        );
        let mut host = Host(None);
        assert_eq!(
            Task::new(&program, 1024).run_slice(&mut host, 1024),
            Ok(Stop::Finished)
        );
        assert_eq!(host.0, Some(136));
        let program = compiler::compile(include_str!("../demos/bounds_trap.vlang")).unwrap();
        assert_eq!(
            Task::new(&program, 1024)
                .run_slice(&mut host, 1024)
                .unwrap_err()
                .cause,
            Trap::Bounds
        );
    }
    #[test_case]
    fn test_wx_jit_execution() {
        let before = jit::active();
        let p = compiler::compile(include_str!("../demos/native_sum.vlang")).unwrap();
        let code = compiler::native::compile(&p).unwrap();
        let page = jit::Writable::allocate().unwrap().emit(&code).seal();
        assert_eq!(jit::active(), before + 1);
        let mut out = compiler::native::Output {
            count: 0,
            values: [0; compiler::native::OUTPUTS],
        };
        assert_eq!(page.execute(&mut out), 0);
        assert_eq!((out.count, out.values[0]), (1, 136));
        drop(page);
        assert_eq!(jit::active(), before);
    }
}
