use crate::log;
use alloc::vec::Vec;
use compiler::{Op, Services, Syscall};
use core::hint::black_box;
use hal::{
    clock::{direct, stamp, trap},
    without_interrupts,
};
fn report(csv: bool, group: &str, label: &str, samples: &mut [u64]) -> u64 {
    samples.sort_unstable();
    let mid = samples.len() / 2;
    let median = if samples.len() % 2 == 1 {
        samples[mid]
    } else {
        samples[mid - 1] + (samples[mid] - samples[mid - 1]) / 2
    };
    if csv {
        log!(
            "{},{},{},{},{},{},guest TSC ticks\n",
            group,
            label,
            samples.len(),
            samples[0],
            median,
            samples[samples.len() - 1]
        );
    } else {
        log!(
            "{} {} {} {}\n",
            label,
            samples[0],
            median,
            samples[samples.len() - 1]
        );
    }
    median
}
pub fn run(n: usize, csv: bool) {
    let Ok(program) = compiler::compile_with_caps("fn main(){kticks();}", common::CapSet::TIMER)
    else {
        log!("benchmark binding failed\n");
        return;
    };
    if !program
        .instructions("main")
        .unwrap()
        .iter()
        .any(|(_, op)| matches!(op, Op::Sys(Syscall::Ticks)))
    {
        log!("missing typed kticks binding\n");
        return;
    }
    let mut traps = Vec::with_capacity(n);
    let mut calls = Vec::with_capacity(n);
    without_interrupts(|| {
        for _ in 0..64 {
            black_box(trap());
            black_box(direct());
        }
        for i in 0..n {
            if i % 2 == 0 {
                traps.push(trap());
                calls.push(direct());
            } else {
                calls.push(direct());
                traps.push(trap());
            }
        }
    });
    if csv {
        log!("BENCH_CSV_START\nbenchmark,mode,iterations,min_cycles,median_cycles,max_cycles,notes\n");
    } else {
        log!(
            "kticks: {} paired samples, guest TSC ticks, CPL0\npath min median max\n",
            n
        );
    }
    report(csv, "syscall", "int80", &mut traps);
    report(csv, "syscall", "direct", &mut calls);
    bounds_benchmark(n.min(31), csv);
    if let Err(e) = native_benchmark(n.min(31), csv) {
        log!("JIT benchmark failed: {}\n", e);
        return;
    }
    if csv {
        log!("BENCH_CSV_END\n");
    }
}

fn native_benchmark(n: usize, csv: bool) -> Result<(), &'static str> {
    use crate::jit::Writable;
    use compiler::native::{Output, OUTPUTS};
    let source = include_str!("../demos/native_sum.vlang");
    let program =
        compiler::compile_with_caps(source, common::CapSet::PRINT).map_err(|_| "VM compilation")?;
    let code = compiler::native::compile(&program)?;
    let (mut seals, mut jits, mut vms) = (
        Vec::with_capacity(n),
        Vec::with_capacity(n),
        Vec::with_capacity(n),
    );
    let mut out = Output {
        count: 0,
        values: [0; OUTPUTS],
    };
    for i in 0..n + 4 {
        let prepared = Writable::allocate()?.emit(&code);
        let (seal, sealed) = without_interrupts(|| {
            let start = stamp();
            let page = prepared.seal();
            (stamp().wrapping_sub(start), page)
        });
        drop(sealed);
        if i >= 4 {
            seals.push(seal);
        }
    }
    let page = Writable::allocate()?.emit(&code).seal();
    for i in 0..n + 4 {
        let mut native = || {
            without_interrupts(|| {
                let start = stamp();
                let status = page.execute(&mut out);
                (stamp().wrapping_sub(start), status)
            })
        };
        let (vm, (jit, status)) = if i % 2 == 0 {
            (time_program(&program), native())
        } else {
            let t = native();
            (time_program(&program), t)
        };
        let vm = vm.ok_or("VM checksum")?;
        if status != 0 || out.count != 1 || out.values[0] != 136 {
            return Err("native checksum");
        }
        if i >= 4 {
            jits.push(jit);
            vms.push(vm);
        }
    }
    if !csv {
        log!(
            "W^X native_sum: {} paired samples, checksum 136\npath min median max\n",
            n
        );
    }
    report(csv, "wx", "seal-flush", &mut seals);
    report(csv, "execution", "native", &mut jits);
    report(csv, "execution", "bytecode", &mut vms);
    Ok(())
}

struct Checksum(Option<i64>);
impl Services for Checksum {
    fn print(&mut self, value: i64) {
        self.0 = Some(value);
    }
    fn print_bool(&mut self, _: bool) {}
    fn ticks(&mut self) -> i64 {
        0
    }
    fn draw(&mut self, _: common::VgaCell) {}
}
fn time_program(program: &compiler::Program) -> Option<u64> {
    let mut task = compiler::Task::new(program, 1024);
    let mut sink = Checksum(None);
    let (elapsed, stop) = without_interrupts(|| {
        let start = stamp();
        let stop = task.run_slice(&mut sink, 1024);
        (stamp().wrapping_sub(start), stop)
    });
    (stop == Ok(compiler::Stop::Finished) && sink.0 == Some(136)).then_some(elapsed)
}
fn bounds_benchmark(n: usize, csv: bool) {
    let source = include_str!("../demos/bounds_bench.vlang");
    let compile = |opt| compiler::compile_with_options(source, common::CapSet::PRINT, opt);
    let (Ok(on), Ok(off)) = (compile(true), compile(false)) else {
        log!("Bounds benchmark compile failed\n");
        return;
    };
    let mut fast = Vec::with_capacity(n);
    let mut baseline = Vec::with_capacity(n);
    for i in 0..n + 4 {
        let (a, b) = if i % 2 == 0 {
            (time_program(&on), time_program(&off))
        } else {
            let b = time_program(&off);
            (time_program(&on), b)
        };
        let (Some(a), Some(b)) = (a, b) else {
            log!("Bounds benchmark checksum failed\n");
            return;
        };
        if i >= 4 {
            fast.push(a);
            baseline.push(b);
        }
    }
    if !csv {
        log!(
            "Bounds elimination: {} paired samples, checksum 136\npath min median max\n",
            n
        );
    }
    let checked = report(csv, "bounds", "bounds-off", &mut baseline);
    let optimized = report(csv, "bounds", "bounds-on", &mut fast);
    if !csv && optimized != 0 && checked != 0 {
        let percent = (checked as i128 - optimized as i128) * 10000 / optimized as i128;
        let sign = if percent < 0 { "-" } else { "" };
        let magnitude = percent.unsigned_abs();
        log!(
            "Median speedup (off/on - 1): {}{}.{:02}%\n",
            sign,
            magnitude / 100,
            magnitude % 100
        );
    }
}
