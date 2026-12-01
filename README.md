# CompOS

CompOS is a bare-metal x86_64 operating system with a compiler built into its kernel. Both are written in Rust. From the shell in QEMU, you can write a VLang program, inspect the bytecode the compiler generates, and run it on the kernel's virtual machine.

The compiler and kernel share the definitions of services such as printing, reading the timer, and drawing to the screen. When a program calls `kdraw`, for example, the compiler checks the arguments and whether the program has permission to draw. The kernel runs the program once those checks pass.

## Features

- **VLang compiler.** The language supports integers, booleans, fixed-size arrays, functions, mutable bindings, `if`/`else`, and `while`. The compiler reports type errors and uninitialized reads with a line and column. The `inspect` command shows tokens, the syntax tree, inferred array index ranges, and bytecode.
- **Array bounds analysis.** The compiler tracks the range of an index through branches and loops. When that range fits the array, it can omit the explicit bytecode bounds check. Use `inspect --no-opt` to compare the instructions for the same program.
- **Task scheduling and fault handling.** The compiler inserts gas charges at calls and loop back-edges. The kernel uses these checkpoints to share CPU time and stop runaway programs. A VM task that divides by zero or accesses an array out of bounds releases its memory and returns control to the shell.
- **Native execution.** The optional x86_64 JIT runs a subset of VLang directly on the CPU. The kernel writes the generated code into a non-executable page, then seals it read-only and executable before calling it.
- **Interactive kernel.** CompOS provides a heap, timer and keyboard interrupts, VGA and serial output, and an in-memory filesystem. Use `ls`, `cat`, and `write` to work with source files. Edits last for the current boot.
- **Inspection and measurement.** `ps` shows task state and gas usage, `mem` shows memory usage, and `tcb` reports how much first-party code lives in the hardware abstraction layer. `bench` measures VM and JIT execution, bounds checks, page sealing, and two same-ring kernel call paths in guest TSC cycles.

## Try it in the shell

At the `compos>` prompt, enter these commands on separate lines.

```text
write choice.vlang fn main() { let x = 7; if x > 5 { kprint(42); } else { kprint(0); } }
inspect choice.vlang
run choice.vlang
```

The program prints `42`. Change `7` to `2` in the first command and run it again to see the other branch print `0`. Type `demo` for a guided tour or `help` for the command list.

## Build and boot

With Rust, Cargo, QEMU, and a host linker installed, run these commands from the repository root on Windows or Linux. Cargo uses the nightly toolchain pinned in `rust-toolchain.toml`.

```sh
cargo +stable install bootimage --version 0.10.3 --locked
cargo image --release
qemu-system-x86_64 -machine pc,accel=tcg -m 128M -drive format=raw,file=target/x86_64-unknown-none/release/bootimage-kernel.bin -serial stdio -no-reboot
```

The [example programs](kernel/demos) are loaded into the guest filesystem at boot. The [benchmark charts](docs/charts) show measurements captured from a Windows-hosted QEMU run.
