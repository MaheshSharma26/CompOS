# CompOS

CompOS is a Rust systems portfolio project that brings a bare-metal x86_64 kernel and a compiler into the same QEMU guest. You can write a program at the guest shell, inspect how the compiler translates it into bytecode, and run it. The kernel owns the page tables, exception handlers, heap, and keyboard driver.

At the `compos>` prompt, try a conditional and inspect the branch instructions it generates.

```text
write choice.vlang fn main() { let x = 7; if x > 5 { kprint(42); } else { kprint(0); } }
inspect choice.vlang
run choice.vlang
```

The program prints `42`. Change `x` to `2` in the first command and run it again to see the other branch print `0`. For a guided tour of capability checks, fault isolation, native execution, and benchmarks, type `demo`.

## Windows PowerShell

From this directory, install the build tools once on a Windows Rust development machine with the MSVC linker available.

```powershell
rustup show active-toolchain
cargo +stable install bootimage --version 0.10.3 --locked
winget install --exact --id SoftwareFreedomConservancy.QEMU
$env:Path += ";$env:ProgramFiles\qemu"
```

The toolchain file selects the nightly, bare-metal target, Rust sources and LLVM tools. Build from this directory so Cargo reads the runner configuration.

```powershell
cargo image
cargo test --locked -p common -p compiler
powershell -NoProfile -ExecutionPolicy Bypass -File .\verify.ps1
```

The host command runs the compiler and VM tests. The PowerShell smoke test boots the kernel and exercises the interactive shell through the emulated PS/2 keyboard.

## Phase 2 · Compiler and VM

```powershell
$env:CARGO_INCREMENTAL = "0"
$env:RUSTFLAGS = "-Dwarnings"
cargo test --locked -p compiler
cargo build --locked -p compiler --target x86_64-unknown-none
Remove-Item Env:RUSTFLAGS
```

A program starts at `fn main()`.

```text
fn main() {
    let values: [i64; 3] = [3, 5, 8];
    let mut i = 0;
    while i < 3 {
        kprint(values[i]);
        i = i + 1;
    }
}
```

The example prints 3, 5 and 8 through the embedding host. The lexer and recursive-descent parser expose tokens and an AST through `compiler::syntax`. Call `compiler::compile_with_caps(source, granted_caps)` to obtain a verified program or a line/column diagnostic. Use `program.instructions("main")` to inspect source-mapped bytecode. Each task shares immutable code and owns its stack, local variables and array values.

The verifier rejects recursive call cycles and bounds each call chain to 16 frames and a conservative total of 128 operand slots. Each function can declare up to 128 local slots. Bindings are immutable unless marked `mut`. An uninitialized binding needs a type annotation and must be assigned on every reachable path before use. Arrays hold 1 to 256 signed integers and use value semantics. Array literal construction also counts towards the operand stack limit.

Function calls, built-in calls and loop back-edges cost one gas unit each. `Task::run_slice` can finish, yield voluntarily, exhaust its slice, or trap with a source location. A suspended task resumes from its saved instruction. Total gas exhaustion is terminal. Gas measures checkpoints, so a straight-line sequence can execute between charges.

## Phase 3 · Interactive kernel

For interactive use, run the following command and type **inside the QEMU window**. The terminal mirrors guest output on COM1. Close the QEMU window to quit.

```powershell
qemu-system-x86_64 -machine pc,accel=tcg -m 128M -drive format=raw,file=target/x86_64-unknown-none/debug/bootimage-kernel.bin -serial stdio -no-reboot
```

On this Windows machine the emulator is also available at `.\target\qemu-portable\qemu-system-x86_64.exe`. Both the emulated keyboard and the serial terminal accept shell input. A fresh boot loads the scripts under `kernel/demos` into RAM. Edits last until the guest shuts down.

At the `compos>` prompt, try these commands in order.

```text
ls
cat fib.vlang
inspect fib.vlang
compile fib.vlang
run fib.vlang
mem
run divzero.vlang
write hello.vlang fn main(){kprint(42);}
run hello.vlang
```

`inspect` shows tokens, the parsed AST, verification and source-mapped instructions. Invalid input stops at its diagnostic. `compile` caches successful bytecode. `run` can compile a file on first use. `write` replaces a file and discards its previous bytecode. The filesystem holds 16 files and the input line limit is 1024 ASCII bytes. Use `help` for the command list and `clear` to clear the screen.

| Demo | Expected result inside the guest |
| --- | --- |
| fib.vlang | Prints 55 |
| bad_type.vlang | Rejects the boolean argument to kprint at line 2 |
| infinite.vlang | Traps with OutOfGas after 1024 loop checkpoints |
| divzero.vlang | Traps with DivideByZero and returns to the prompt |
| vga_demo.vlang | With `--cap=print,vga`, draws a red stripe of 80 cells and prints true |
| cap_vga.vlang | With `--cap=print,vga`, draws a two-color pattern and prints 16 |

## Phase 4 · Concurrent tasks and syscall measurements

Run these commands at `compos>` to launch three tasks in one batch. The first `ps` shows live progress. The second shows how each task stopped.

```text
spawn infinite.vlang infinite.vlang divzero.vlang
ps
wait
ps
mem
bench 501
```

The single-core scheduler rotates among up to eight tasks. Each PIT tick makes a scheduling turn available. Each background turn runs up to two gas checkpoints or until an explicit yield, termination or fault. Foreground `run` uses up to 64 gas checkpoints per turn and lets other runnable tasks take their turns. Gas preemption occurs inside the VM at compiler-inserted checkpoints. The timer handler only updates the clock. Each task gets 1024 gas in total.

`ps` reports PID, state or terminal fault, consumed gas, live VM heap payload bytes, payload bytes released at termination, scheduling turns and filename. VM bytes count frame, local, array and operand-buffer capacities. Shared bytecode and allocator padding are excluded. A running task retains its original verified bytecode across edits. Completed slots hold fixed-size status records and are reused oldest first. `mem` separately reports live kernel heap usage and the payload bytes released by the most recent task fault.

### Reproduce the benchmark on Windows

```powershell
Set-Location D:\OS\CompOS
powershell -NoProfile -ExecutionPolicy Bypass -File .\verify.ps1 -Release
```

The verification script boots an optimized image with one x86_64 virtual CPU, QEMU TCG, and 128 MiB of guest RAM. It checks the task table while two infinite loops are making progress, waits for termination, compares allocator usage before and after the batch, and runs two 501-pair benchmark trials. The raw guest log is written to `target/phase4-release-*.log`. Use `cargo image --release` to rebuild just the optimized disk.

`bench [N]` accepts 1 through 10001 sample pairs. It validates the VLang binding for `kticks()`, then times calls to that kernel service through a native function call and through interrupt vector 0x80. Both execute at CPL0 using the same address space. The timed interval covers dispatch and the service. Compilation, VM instruction dispatch, allocation and console output occur outside the timed interval.

The benchmark warms each path 64 times, alternates the measurement order, masks guest interrupts during sampling and reports raw minimum, median and maximum guest TSC deltas. The readings include timestamp overhead. LFENCE instructions order execution around each RDTSC. [Intel instruction reference](https://cdrdv2-public.intel.com/868137/325462-089-sdm-vol-1-2abcd-4.pdf)

For a report, identify these as **same-ring dispatch measurements under QEMU**. A user/kernel privilege transition and a page-table change would require a separate experiment. Host scheduling can affect the spread, and guest TSC ticks under TCG do not establish physical CPU latency. [QEMU timing documentation](https://www.qemu.org/docs/master/devel/tcg-icount.html)

## Phase 6A · Compile-time capabilities

The shell grants printing and timer reads by default. Put `--cap=LIST` before the filename on `compile`, `run`, `inspect` or `spawn` to specify the complete set of grants. Use lowercase comma-separated names, or the single word `none` or `all`.

| Grant | Permitted primitives |
| --- | --- |
| print | kprint, kprint_bool |
| timer | kticks |
| vga | kdraw |
| sched | kyield |

At the guest prompt, the first command reports a compile error at the call to `kdraw` in the helper function. The second draws 16 alternating cells. The third checks that a previously privileged build still requires a fresh grant.

```text
run cap_vga.vlang
run --cap=print,vga cap_vga.vlang
run cap_vga.vlang
```

The verifier checks every function body. Successful verification emits the existing syscall bytecode. Each file caches bytecode for one exact grant set. Changing the grant set triggers verification again. Running tasks retain the grant decision for the immutable program they started with. The embedding API `compile_with_caps` takes an explicit policy. The older `compiler::compile(source)` entry point grants all capabilities for compatibility with trusted host callers.

From PowerShell, `cargo test --locked -p compiler` runs the capability tests and `powershell -NoProfile -ExecutionPolicy Bypass -File .\verify.ps1 -Release` exercises the grant and denial commands in QEMU and checks the actual VGA cells.

## Phase 6B · Bounds analysis

At the guest prompt, compare the two disassemblies and run the checked fault case.

```text
inspect bounds_bench.vlang
inspect --no-opt bounds_bench.vlang
run bounds_trap.vlang
run bounds_bench.vlang
bench 31
```

The benchmark program writes and reads 16 array elements and sums them to 136. The inspector counts static access sites. It shows two sites with index interval [0, 15], one load and one store. Disabling optimization retains both guards. The fault demo passes an out-of-range argument into a function whose parameter range is unknown, so the VM reports a task fault and returns to the shell.

The verifier tracks signed intervals through assignments, comparisons, branches, and loop back-edges. Loop headers widen until they contain both the entry state and every possible next iteration. The true guard narrows the interval inside the loop; the false guard applies at exit. Arithmetic uses 128-bit endpoints and falls back to the full signed range on possible overflow. Calls retain value semantics. Parameters start unknown and nested-loop summaries conservatively discard ranges for variables that could change.

`compile_with_options(source, caps, opt_bounds_elision)` returns a verified program with a per-access `bounds` report. The default enables elision. Only a proven interval wholly inside the fixed array length permits the compiler to omit the VLang bounds guard. As of 7A both bytecode paths use safe Rust slice access for the final memory operation. Dynamic indexing retains the explicit VLang guard and its source-mapped fault.

`bench N` also compiles the bundled bounds benchmark with optimization on and off and times both versions under the same print grant. The console stays outside the timed region. The harness checks the result of every execution, discards four warm-up pairs and alternates measurement order for up to 31 pairs. It prints min/median/max guest TSC ticks and signed median speedup as `100 × (median_off / median_on − 1)`. A negative value indicates a slower optimized run in that sample.

## Phase 6C · Native execution and W^X protection

At the guest prompt, run the arithmetic demo through each backend, then exercise the hardware permission checks.

```text
run native_sum.vlang
run --jit native_sum.vlang
wxtest write
wxtest exec
mem
bench 31
```

Both executions print 136. The optional x86_64 backend lowers verified main-function bytecode into a single page. It supports i64 locals, signed addition, subtraction, multiplication, negation, comparisons, Boolean control flow, loops and integer printing. It also supports signed division and remainder and a single local array initialized from a literal that fits the native slot budget. It preserves overflow, division-by-zero, bounds and gas faults. Each call or loop back-edge pays the existing gas charge. Native execution is foreground-only and buffers integer output until return. Unsupported operations, including multiple array locals, user-function calls, and other syscalls, produce a diagnostic. Use ordinary `run` for those programs. Capability verification takes place before native lowering.

The kernel checks CPU NX support, enables EFER.NXE and CR0.WP, marks writable boot mappings NX, and protects writable aliases of executable frames. A boot-time page-table audit checks those invariants. A dedicated 2 MiB physical arena supplies 512 reusable 4 KiB frames. Its inherited direct-map alias is removed before the first allocation. New JIT mappings start writable and non-executable with INT3 padding. Sealing consumes the writable owner, updates the leaf to read-only executable, and flushes the translation. Dropping the owner unmaps the page, flushes it and returns the frame to the arena. Page-table storage for the arena persists across runs.

The write probe expects a supervisor protection fault with error 0x3. The instruction-fetch probe expects 0x11. Recovery checks the armed probe, error bits, CR2 address and saved instruction pointer before returning through a dedicated assembly recovery point. An unrelated page fault follows the kernel's fatal exception path. Each probe prints the fault address and decoded error. `mem` reports live JIT frames.

The benchmark times the seal and TLB flush separately from execution. It compares repeated execution of one warmed sealed page with bytecode execution of the same source, checks every result, and reports guest TSC min/median/max. Compilation, page allocation and terminal output occur outside the execution measurements. The measured paths include their respective execution setup and teardown. Use the optimized QEMU image for report figures.

In two Windows-hosted QEMU release trials of 31 paired executions, the median guest TSC readings for `native_sum.vlang` were as follows. The debug-image verification was also running on the host during these samples, so report the environment alongside the timings.

| Operation | Trial 1 median | Trial 2 median |
| --- | ---: | ---: |
| Seal and TLB flush | 1,255 | 1,405 |
| Execute warmed native code | 2,304 | 2,187 |
| Execute bytecode | 47,818 | 47,794 |

From the workspace directory on Windows, run `cargo test --locked -p compiler` and `powershell -NoProfile -ExecutionPolicy Bypass -File .\verify.ps1 -Release`. The latter builds the image, boots QEMU, checks both hardware faults, and compares actual allocator usage and JIT frame counts across successful execution, rejected code and native faults.

## Phase 7A · First-party trusted computing base

The HAL owns the BIOS entry shim, page tables, allocator, interrupt handlers, devices, TSC reader, native emitter and W^X page owners. Its hardware feature is enabled for the freestanding kernel. The compiler can use its portable native encoder in host tests without initializing hardware. Common, compiler and kernel each enforce `#![forbid(unsafe_code)]`. HAL enforces `#![deny(unsafe_op_in_unsafe_fn)]`.

The shell, RAMFS, scheduler, verifier, VM and benchmark orchestration remain in the safe crates. The JIT API accepts an opaque HAL-produced code image. HAL validates native stack heights, merge points, local offsets and metered backward branches before issuing one. VGA writes take a bounded cell, and page-table initialization and page-fault recovery stay internal to HAL.

Type `tcb` in the guest. Cargo runs `kernel/build.rs` on the host whenever an audited source directory changes. It tokenizes Rust recursively under each crate's `src` directory and counts each nonblank physical line containing code once. Mixed code/comment lines count. Comment-only lines and blank lines do not. The last columns count the literal Rust token pairs `unsafe {` and `unsafe fn`, ignoring whitespace, comments and the contents of literals. Other constructs, including foreign declarations and unsafe impls, still contribute to HAL LOC.

The denominator is first-party source in those four directories, including test modules located under `src`. External dependencies, generated files, integration tests outside `src`, build scripts and toolchains are outside the metric. The percentage describes this source boundary; it does not establish correctness of HAL, the verifier, or their dependencies.

From Windows PowerShell, verify the split and run the headless guest suite with:

```powershell
Set-Location D:\OS\CompOS
cargo test --locked -p common -p compiler -p hal
cargo build --locked --workspace --target x86_64-unknown-none
powershell -NoProfile -ExecutionPolicy Bypass -File .\verify.ps1 -Release
```

## Kernel entry and verification

- `kernel/src/main.rs` supplies the safe kernel continuation, checks heap-backed Box, Vec and String values, and starts the shell. The boot shim in hal/src/lib.rs initializes the CPU and allocator, triggers INT3 and waits for an actual timer tick.
- `hal/src/cpu.rs` installs the GDT, TSS and IDT. Double faults get a dedicated 16 KiB stack. Breakpoints resume. Divide, page and double faults report a fatal guest error and halt. The PIT runs at approximately 100 Hz. IRQ1 decodes translated set-1 keyboard scancodes.
- `hal/src/memory.rs` consumes bootloader-marked usable frames, walks the active page tables through the physical-memory mapping, maps a 4 MiB heap and initializes its free list. The shell reports allocator usage with `mem`.
- `hal/src/console.rs` mirrors output to VGA text memory and COM1. Its writes exclude maskable interrupts on the single guest CPU.
- `verify.ps1` checks boot, keyboard input, all five compiler demos, live edits and the VGA memory contents. It compares heap usage before and after the two runtime faults with their programs already compiled. Each run keeps a serial log and VGA snapshots under `target`.

On a Linux host with Rust, bootimage and QEMU installed, use the same Cargo build and QEMU commands. The smoke script requires PowerShell.

## Phases 7C through 7E on Windows

From this directory in PowerShell, run the host suite, guest tests, and demo capture.

```powershell
$env:Path = "$PWD\target\qemu-portable;$env:Path"
cargo test --locked -p common -p compiler -p hal
cargo test --locked -p kernel --features qemu-tests --test guest --target x86_64-unknown-none -Zpanic-abort-tests
cargo image --release
python scripts/capture_demo.py --release
python scripts/plot_benchmarks.py target/bench.log
```

The capture script boots QEMU, exercises both sides of an if/else program, advances the six interactive demo stages, runs the automatic demo and records the benchmark CSV. The plotting command requires matplotlib and writes three PNGs to docs/charts. The syscall benchmark measures two CPL0 paths inside QEMU.

For a live presentation, type `demo` at the guest prompt and press Enter between stages. Use `demo --auto` for continuous presentation or `bench --csv` for just the timings.
