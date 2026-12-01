"""Turn one complete CompOS serial benchmark capture into three report figures."""
import argparse
import csv
from pathlib import Path

import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt

GROUPS = [
    ("syscalls", "Kernel service call", [("syscall", "int80", "Software interrupt"), ("syscall", "direct", "Direct call")]),
    ("bounds", "Array loop", [("bounds", "bounds-off", "Checked"), ("bounds", "bounds-on", "Range-elided")]),
    ("execution", "Execution and page sealing", [("execution", "bytecode", "Bytecode VM"), ("execution", "native", "Sealed JIT"), ("wx", "seal-flush", "Seal + TLB flush")]),
]


def read_capture(path):
    lines = path.read_text(encoding="utf-8").splitlines()
    end = max((i for i, line in enumerate(lines) if line == "BENCH_CSV_END"), default=-1)
    start = max((i for i, line in enumerate(lines[:end]) if line == "BENCH_CSV_START"), default=-1)
    if start < 0 or end < 0:
        raise ValueError("Missing complete BENCH_CSV block")
    rows = {}
    for row in csv.DictReader(lines[start + 1:end]):
        key = row["benchmark"], row["mode"]
        stats = tuple(int(row[k]) for k in ("iterations", "min_cycles", "median_cycles", "max_cycles"))
        n, low, mid, high = stats
        if key in rows or n <= 0 or not 0 < low <= mid <= high:
            raise ValueError(f"Invalid benchmark row {row}")
        rows[key] = stats
    expected = {(group, mode) for _, _, series in GROUPS for group, mode, _ in series}
    if rows.keys() != expected:
        raise ValueError(f"Unexpected or missing series: {rows.keys() ^ expected}")
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("--out", type=Path, default=Path(__file__).resolve().parents[1] / "docs/charts")
    args = parser.parse_args()
    rows = read_capture(args.log)
    args.out.mkdir(parents=True, exist_ok=True)
    print("| Benchmark | Mode | Samples | Min cycles | Median cycles | Max cycles |")
    print("|---|---|---:|---:|---:|---:|")
    for filename, title, series in GROUPS:
        fig, ax = plt.subplots(figsize=(6, 4), layout="constrained")
        for i, (group, mode, label) in enumerate(series):
            n, low, mid, high = rows[group, mode]
            print(f"| {group} | {label} | {n} | {low} | {mid} | {high} |")
            ax.bar(i, mid, color=["#296886", "#40846c", "#b97e30"][i], width=.55,
                   yerr=[[mid-low], [high-mid]], capsize=5)
        ax.set_xticks(range(len(series)), [entry[2] for entry in series])
        ax.set(title=title, ylabel="Guest TSC cycles (median, min to max)")
        ax.ticklabel_format(axis="y", style="plain")
        ax.spines[["right","top"]].set_visible(False)
        fig.savefig(args.out / f"{filename}.png", dpi=300)
        plt.close(fig)


if __name__ == "__main__":
    main()
