"""Exercise the CompOS demo via PS/2 and COM1 and save its real benchmark log."""
import argparse
from pathlib import Path
import shutil
import subprocess
from time import monotonic, sleep

ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--log", type=Path, default=ROOT / "target/bench.log")
    parser.add_argument("--release", action="store_true")
    args = parser.parse_args()
    qemu = shutil.which("qemu-system-x86_64") or ROOT / "target/qemu-portable/qemu-system-x86_64.exe"
    profile = "release" if args.release else "debug"
    disk = ROOT / f"target/x86_64-unknown-none/{profile}/bootimage-kernel.bin"
    with args.log.open("wb"):
        pass
    with subprocess.Popen([qemu, "-machine", "pc,accel=tcg", "-m", "128M", "-drive",
                           f"format=raw,file={disk}", "-display", "none", "-serial",
                           f"file:{args.log.resolve()}", "-monitor", "stdio", "-no-reboot"],
                          stdin=subprocess.PIPE, stdout=subprocess.DEVNULL) as proc:
        try:
            with args.log.open("rb") as log:
                exercise(proc, log)
        finally:
            proc.kill()
    print(f"Interactive and automatic demos passed. Serial capture: {args.log}")


def exercise(proc, log):
    pending = bytearray()

    def wait(marker):
        deadline = monotonic() + 90
        while marker not in pending:
            if monotonic() >= deadline or proc.poll() is not None:
                raise RuntimeError(f"Guest stopped or timed out waiting for {marker!r}; see {log.name}")
            pending.extend(log.read())
            sleep(.02)
        end = pending.index(marker) + len(marker)
        observed = bytes(pending[:end])
        del pending[:end]
        return observed

    keys = {" ": "spc", ".":"dot", "-":"minus", ";":"semicolon", "=":"equal",
            "{":"shift-bracket_left", "}":"shift-bracket_right", "(":"shift-9",
            ")":"shift-0", ">":"shift-dot"}

    def send(line):
        for ch in line.decode("ascii") + "\n":
            key = "ret" if ch == "\n" else keys.get(ch,ch)
            proc.stdin.write(f"sendkey {key} 10\n".encode())
            proc.stdin.flush()
            sleep(.07)

    wait(b"compos> ")
    for value, expected in [(7, b"42"), (2, b"0")]:
        send(f"write choice.vlang fn main() {{ let x = {value}; if x > 5 {{ kprint(42); }} else {{ kprint(0); }} }}".encode())
        wait(b"compos> ")
        send(b"run choice.vlang")
        if expected not in wait(b"compos> ").splitlines():
            raise RuntimeError("Unexpected if/else result")
    send(b"demo")
    for i in range(1, 7):
        wait(f"Stage {i} of 6".encode())
        if i != 6:
            wait(b"Press Enter to continue > ")
            send(b"")
    wait(b"compos> ")
    send(b"demo --auto")
    output = wait(b"compos> ")
    for marker in [b"TCB share:", b"CapabilityDenied", b"Finished cap_vga", b"2 eliminated",
                   b"DivideByZero", b"Bounds", b"Heap change after both tasks: 0 bytes",
                   b"Finished native_sum.vlang (JIT)", b"seal-flush"]:
        if marker not in output:
            raise RuntimeError(f"Missing demo observation {marker!r}")
    send(b"bench --csv")
    wait(b"BENCH_CSV_END")
    wait(b"compos> ")




if __name__ == "__main__":
    main()
