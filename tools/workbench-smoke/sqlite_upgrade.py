"""Read a copied, stopped older QA workspace with the rebuilt engine.

Never runs simulations, mutates the source, or reuses the destination. Requires
an inactive source containing terminal jobs; use a prior isolated QA workspace.
"""
import argparse
from contextlib import closing
import fcntl
import hashlib
import json
from pathlib import Path
import shutil
import sqlite3
import subprocess
from urllib.parse import quote


def inventory(root, artifacts_only=False):
    result = {}
    for path in sorted(root.rglob("*")):
        if path.is_symlink():
            raise RuntimeError("QA source must not contain symlinks")
        if path.is_file():
            relative = path.relative_to(root)
            if artifacts_only and relative.parts[0] == ".kiln":
                continue
            result[str(relative)] = hashlib.sha256(path.read_bytes()).hexdigest()
    return result


def snapshot(root):
    uri = "file:" + quote(str(root / ".kiln/registry.sqlite"), safe="/") + "?mode=ro"
    with closing(sqlite3.connect(uri, uri=True)) as db:
        jobs = {key: json.loads(data) for key, data in db.execute("SELECT id,data FROM jobs")}
        committed = db.execute("SELECT COUNT(*) FROM committed_evidence").fetchone()[0]
        integrity = db.execute("PRAGMA quick_check").fetchone()[0]
    return {"jobs": jobs, "committed_rows": committed, "integrity": integrity}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ["kiln", "db", "source", "output"]:
        parser.add_argument("--" + flag, type=Path, required=True)
    args = parser.parse_args()
    engine, card_db, source = (p.resolve(strict=True) for p in [args.kiln, args.db, args.source])
    output = args.output.absolute()
    output.mkdir(mode=0o700, exist_ok=False)
    workspace = output / "workspace"
    lock_path = source / ".kiln/service.lock"
    if lock_path.is_symlink():
        raise RuntimeError("QA owner lock must be a regular file")
    with lock_path.open("rb") as source_lock:
        # Match the service's OS-held owner lock; an active source is never copied.
        fcntl.flock(source_lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        source_before = inventory(source)
        shutil.copytree(source, workspace)
        if inventory(source) != source_before:
            raise RuntimeError("source changed while copied")
    before = snapshot(workspace)
    if not before["jobs"] or any(job["state"] not in ["complete", "cancelled", "failed"] for job in before["jobs"].values()):
        raise RuntimeError("QA source must contain only terminal jobs")
    artifacts_before = inventory(workspace, artifacts_only=True)
    calls = []

    def cli(*arguments):
        result = subprocess.run([str(engine), *arguments], text=True, capture_output=True, timeout=30)
        record = {"args": list(arguments), "exit_code": result.returncode, "stdout": result.stdout, "stderr": result.stderr}
        calls.append(record)
        (output / "calls.json").write_text(json.dumps(calls, indent=2) + "\n")
        if result.returncode:
            raise RuntimeError("copied-workspace CLI command failed; inspect calls.json")
        return json.loads(result.stdout)

    try:
        cli("service", "start", "--workspace", str(workspace), "--db", str(card_db), "--json")
        page = cli("jobs", "list", "--workspace", str(workspace), "--page-size", "100", "--json")
        observed = {job["run_id"]: job for job in page["jobs"]}
        if page.get("next_cursor") or observed != before["jobs"]:
            raise RuntimeError("old original job metadata differs under the rebuilt engine")
    finally:
        cli("service", "stop", "--workspace", str(workspace), "--json")
    after = snapshot(workspace)
    if after != before or inventory(workspace, artifacts_only=True) != artifacts_before:
        raise RuntimeError("original job/evidence/artifact state changed")
    if inventory(source) != source_before:
        raise RuntimeError("source evidence changed")
    summary = {"passed": True, "scope": "stopped older QA workspace copied before use; no provider calls or simulations", "source": str(source), "copied_workspace": str(workspace), "engine_sha256": hashlib.sha256(engine.read_bytes()).hexdigest(), "original_jobs": len(observed), "committed_evidence_rows": before["committed_rows"], "checks": ["inactive source owner lock", "source file hashes unchanged", "copied SQLite quick_check", "old original job metadata identical through actual new service/CLI", "no new committed evidence", "original artifacts unchanged", "cooperative shutdown of copied service only"]}
    (output / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
