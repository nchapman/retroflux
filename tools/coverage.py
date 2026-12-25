"""Run routine Rust coverage, optionally adding the live device suites."""

import argparse
import os
import re
import subprocess
from collections import Counter
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
EXPORTS = ("retroflux-libretro-export", "retroflux-test-core", "retroflux-pulse-libretro")


def cov(*args, exports=False):
    env = os.environ.copy()
    if exports:
        # Different test cores export the same retro_* names. Keep unused definitions
        # and their counters together so LLVM can match every function hash. Applying
        # this to desktop dependencies can pull in unavailable platform symbols.
        env["RUSTFLAGS"] = env.get("RUSTFLAGS", "") + " -C link-dead-code=yes"
    subprocess.run(["cargo", "llvm-cov", *args], cwd=ROOT, env=env, check=True)


def test(*args, exports=False):
    cov("--locked", "--no-report", *args, exports=exports)


def summarize(lcov):
    # cargo-llvm-cov excludes integration tests and tests.rs, but not the trailing
    # inline test modules in production files. Keep the raw reports intact.
    total = Counter()
    hits = Counter()
    for record in lcov.split("end_of_record"):
        source = re.search(r"^SF:(.+)$", record, re.MULTILINE)
        if not source:
            continue
        try:
            path = (ROOT / source[1]).resolve().relative_to(ROOT)
        except ValueError:
            # LLVM may include dependency or toolchain sources outside the checkout.
            continue
        if len(path.parts) < 4 or path.parts[2] != "src":
            continue
        if path.parts[0] not in ("apps", "crates", "cores", "tools"):
            continue
        if path.name in ("bindings.rs", "tests.rs") or "tests" in path.parts:
            continue
        code = (ROOT / path).read_text(encoding="utf-8")
        tests = re.search(r"^#\[cfg\(test\)\]\nmod tests \{.*?^\}", code, re.MULTILINE | re.DOTALL)
        excluded = ()
        if tests:
            start = code.count("\n", 0, tests.start()) + 1
            excluded = range(start, start + tests[0].count("\n") + 1)
        package = path.parts[1]
        for line, count in re.findall(r"^DA:(\d+),(\d+)", record, re.MULTILINE):
            if int(line) not in excluded:
                total[package] += 1
                hits[package] += int(count) > 0
    if not total:
        raise ValueError("no instrumented Rust source lines in coverage report")
    hits["Total"] = sum(hits.values())
    total["Total"] = sum(total.values())
    return {name: (hits[name], total[name]) for name in total}


def require_minimum(counts):
    hits, total = counts["Total"]
    if hits * 100 < total * 90:
        raise SystemExit(f"Routine production line coverage {hits}/{total} is below 90%")


def report(name):
    dest = ROOT / "target" / "coverage" / name
    dest.mkdir(parents=True, exist_ok=True)
    lcov = dest / "coverage.lcov"
    cov("report", "--lcov", "--output-path", lcov)
    cov("report", "--html", "--output-dir", dest)
    print(f"{name} production line coverage: {dest / 'html/index.html'}")
    counts = summarize(lcov.read_text(encoding="utf-8"))
    for package, (hits, total) in counts.items():
        print(f"{package:28} {hits:5}/{total:5} {hits/total:7.1%}")
    return counts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--devices", action="store_true")
    args = parser.parse_args()
    cov("clean", "--workspace", "--locked")
    test("--workspace", *(f"--exclude={p}" for p in EXPORTS))
    test(*(f"--package={p}" for p in EXPORTS), exports=True)
    test("-p", "retroflux-libretro-export", "--features", "oracle", "--test", "export", exports=True)
    # These tests supply GL procedures and frontend callbacks, not a live device.
    test("-p", "retroflux-graphics", "--features", "gl,gles")
    test("-p", "retroflux-libretro-export", "--features", "gl,gles",
         "--test", "hardware", "--test", "gles", exports=True)
    require_minimum(report("routine"))
    if args.devices:
        test("-p", "retroflux-video", "--", "--ignored", "presenter::")
        test("-p", "retroflux", "--test", "windowed", "--test", "saves", "--test", "states", "--", "--ignored")
        test("-p", "retroflux", "--test", "audio", "--", "--ignored")
        report("combined")


if __name__ == "__main__":
    main()
