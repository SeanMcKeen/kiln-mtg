"""Measure separate synthetic archive processes with per-process peak RSS.

Unix only. No providers/downloads. Build the release Rust example first.
"""
import argparse
import hashlib
import json
import os
import pathlib
import platform
import statistics
import subprocess
import sys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=pathlib.Path, required=True)
    parser.add_argument("--output", type=pathlib.Path, required=True)
    parser.add_argument("--turns", type=int, nargs="+", default=[1000, 5000, 10000])
    parser.add_argument("--samples", type=int, default=5)
    args = parser.parse_args()
    if not hasattr(os, "wait4") or args.samples < 5 or any(t < 1 or t > 100000 for t in args.turns):
        parser.error("requires Unix wait4, at least five samples, and turn limits 1..100000")
    binary = args.binary.resolve(strict=True)
    output = args.output.absolute()
    output.mkdir(mode=0o700, parents=False, exist_ok=False)
    observations = []
    for turns in args.turns:
        # Interleave modes to reduce systematic order/temperature bias.
        for sample in range(args.samples + 1):
            modes = ["buffered", "archived"] if sample % 2 == 0 else ["archived", "buffered"]
            for mode in modes:
                label = f"{turns}-{sample}-{mode}"
                with (output / f"{label}.stdout.json").open("wb") as stdout, (output / f"{label}.stderr").open("wb") as stderr:
                    process = subprocess.Popen([str(binary), mode, str(turns)], stdout=stdout, stderr=stderr)
                    _, status, usage = os.wait4(process.pid, 0)
                    process.returncode = os.waitstatus_to_exitcode(status)
                    if process.returncode:
                        raise RuntimeError(f"{label} exited {process.returncode}; inspect saved stderr")
                value = json.loads((output / f"{label}.stdout.json").read_text())
                if value["build_profile"] != "release":
                    raise RuntimeError("use a release binary")
                value.update({"sample": sample, "warmup": sample == 0,
                              "peak_rss_bytes": usage.ru_maxrss if sys.platform == "darwin" else usage.ru_maxrss * 1024,
                              "user_seconds": usage.ru_utime, "system_seconds": usage.ru_stime})
                observations.append(value)
                print(f"{label}: {value['events']} events, {value['elapsed_ms']:.1f} ms, {value['peak_rss_bytes'] / 1048576:.2f} MiB", flush=True)
    summaries = []
    for turns in args.turns:
        hashes = {o["final_hash"] for o in observations if o["requested_turn_limit"] == turns}
        if len(hashes) != 1:
            raise RuntimeError(f"buffered/archive hashes differ at {turns} turns")
        for mode in ["buffered", "archived"]:
            rows = [o for o in observations if o["requested_turn_limit"] == turns and o["mode"] == mode and not o["warmup"]]
            def summary(field):
                values = [o[field] for o in rows]
                return {"median": statistics.median(values), "min": min(values), "max": max(values)}
            summaries.append({"turn_limit": turns, "mode": mode, "samples": len(rows),
                              "events": rows[0]["events"], "final_hash": rows[0]["final_hash"],
                              "elapsed_ms": summary("elapsed_ms"), "peak_rss_bytes": summary("peak_rss_bytes"),
                              "peak_retained_event_rows": summary("peak_retained_event_rows")})
    evidence = {"format": "kiln-history-measurements/1", "platform": platform.platform(),
                "machine": platform.machine(), "cpu_count": os.cpu_count(),
                "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
                "scope": "synthetic engine/archive boundary; not managed capture or native UI acceptance",
                "summaries": summaries, "observations": observations}
    (output / "measurements.json").write_text(json.dumps(evidence, indent=2) + "\n")
    print(f"Saved {output / 'measurements.json'}", flush=True)


if __name__ == "__main__":
    main()
