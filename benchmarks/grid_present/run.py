"""Compare the visible cached grid before and after RUI #463 on a Mac."""

import csv
import os
import shutil
import sys
import statistics
import subprocess
import tempfile
from collections import defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
BASE = "a7fcf72ffe6539ce268c0b4f95c336816323fb80"
CONTROL = "81af26a8315b2273b9fdc09b32f9ae2c04c80171"  # parent of #463
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT)


def build(work, version):
    tree = work / str(version)
    tree.mkdir()
    archive = git("archive", BASE, "Cargo.toml", "Cargo.lock", "build.rs", "src",
                  "benches", "benchmarks/gpui_compare/gpu_time.rs")
    subprocess.run(["tar", "-xf", "-"], cwd=tree, input=archive, check=True)
    if version == 29:
        for path in ["Cargo.toml", "Cargo.lock", "src/renderer/wgpu/surface.rs",
                     "src/renderer/wgpu/target.rs", "src/renderer/wgpu/tests.rs"]:
            (tree / path).write_bytes(git("show", f"{CONTROL}:{path}"))
    instrument(tree)
    (tree / "src/bin").mkdir(exist_ok=True)
    shutil.copyfile(HERE / "probe.rs", tree / "src/bin/grid_present.rs")
    subprocess.run([
        "cargo", "rustc", "--locked", "--release", "--jobs", "3", "--bin", "grid_present",
        "--no-default-features", "--features", "wgpu", "--", f"-Clink-arg={work}/window.o"
    ], cwd=tree, env={**os.environ, "CARGO_TARGET_DIR": str(TARGET)}, check=True)
    shutil.copy(TARGET / "release/grid_present", work / f"present-{version}")


def instrument(tree):
    """Expose the real submission and time RUI's own callback, only in this archive."""
    def replace(file, old, new):
        path = tree / "src/renderer/wgpu" / file
        text = path.read_text()
        if text.count(old) != 1:
            raise RuntimeError(f"expected one {old!r} in {path}")
        path.write_text(text.replace(old, new))

    replace("mod.rs", "    frame_stats: WgpuFrameStats,",
            "    pub bench_submission: Option<wgpu::SubmissionIndex>,\n    frame_stats: WgpuFrameStats,")
    replace("mod.rs", "            frame_stats: WgpuFrameStats::default(),",
            "            bench_submission: None,\n            frame_stats: WgpuFrameStats::default(),")
    replace("encode.rs", "self.queue.submit([encoder.finish()]);",
            "self.bench_submission = Some(self.queue.submit([encoder.finish()]));")
    replace("encode.rs", "self.queue.on_submitted_work_done(move || {", """
        unsafe extern "C" { fn probe_frame() -> u32; fn probe_drawn(i: u32); }
        let tag = unsafe { probe_frame() };
        self.queue.on_submitted_work_done(move || {
            unsafe { probe_drawn(tag) };""")


def p95(values):
    return sorted(values)[round((len(values) - 1) * .95)]


def summarize(path):
    with path.open() as source:
        rows = [{k: float(v) for k, v in row.items()} for row in csv.DictReader(source)]
    samples = rows[20:]
    if len(rows) != 140 or any(r["render_callback"] < r["start"] for r in samples):
        raise RuntimeError(f"incomplete render trace in {path}")
    shown = [r for r in samples if r["present_count"] == 1 and r["presented"] > 0]
    cadence = []
    for r in shown:
        previous = rows[int(r["turn"]) - 1]["presented"]
        if previous > 0:
            cadence.append((r["presented"] - previous) * 1000)
    if not cadence or min(cadence) <= 0:
        raise RuntimeError(f"missing or invalid presentation timestamps in {path}")

    def latency(name):
        return p95([(r[name] - r["start"]) * 1000 for r in samples])

    return dict(
        shown=len(shown), warmup=sum(r["presented"] > 0 for r in rows[:20]),
        late=sum(x > 1.5 * statistics.median(cadence) for x in cadence),
        frame=latency("end"), fence=latency("ready"), render_callback=latency("render_callback"),
        present_callback=latency("present_callback"), cadence=p95(cadence),
        display=p95([(r["presented"] - r["start"]) * 1000 for r in shown]),
        gpu=statistics.median(r["gpu_ms"] for r in samples), footprint=samples[0]["footprint_mib"],
    )


def measure(work, out):
    groups = defaultdict(list)
    for turn in range(1, 6):
        for depth in ([1, 3] if turn % 2 else [3, 1]):
            for version in ([29, 30] if turn % 2 else [30, 29]):
                path = out / f"visible-{turn}-{version}-{depth}.csv"
                print(path, flush=True)
                with path.open("w") as data, path.with_suffix(".log").open("w") as log:
                    subprocess.run([work / f"present-{version}", str(depth)],
                                   stdout=data, stderr=log, timeout=25, check=True)
                groups[version, depth].append(summarize(path))
    for (version, depth), group in sorted(groups.items()):
        print(f"wgpu={version} depth={depth}", end="")
        for key in group[0]:
            combine = sum if key in ("shown", "warmup", "late") else statistics.median
            print(f" {key}={combine(r[key] for r in group):.4f}", end="")
        print()


if __name__ == "__main__":
    if sys.platform != "darwin":
        sys.exit("This benchmark needs AppKit and a visible Metal display.")
    TARGET.mkdir(parents=True, exist_ok=True)
    output = Path(tempfile.mkdtemp(prefix="grid-traces-", dir=TARGET))
    with tempfile.TemporaryDirectory(prefix="grid-build-", dir=TARGET) as work:
        work = Path(work)
        subprocess.run(["clang", "-O3", "-fobjc-arc", "-fblocks", "-c", HERE / "window.m",
                        "-o", work / "window.o"], check=True)
        for version in (30, 29):
            build(work, version)
        measure(work, output)
