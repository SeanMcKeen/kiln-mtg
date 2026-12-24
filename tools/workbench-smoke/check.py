"""Local managed-service checks. Uses passive policies and an existing card DB.

Creates a new evidence directory; never reuses or deletes an existing workspace.
No provider, package registry, or data download is contacted. See README.md.
"""
import argparse
import concurrent.futures
import hashlib
import json
import pathlib
import selectors
import shutil
import subprocess
import threading
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("kiln", "db", "deck", "output"):
        parser.add_argument("--" + flag, type=pathlib.Path, required=True)
    args = parser.parse_args()
    kiln, db, deck = (p.resolve(strict=True) for p in (args.kiln, args.db, args.deck))
    root = args.output.absolute()
    root.mkdir(mode=0o700, parents=False, exist_ok=False)
    workspace = root / "workspace"
    sequence = 0
    sequence_lock = threading.Lock()

    def cli(*arguments, workspace_arg=True, allow_error=False):
        nonlocal sequence
        with sequence_lock:
            sequence += 1
            number = sequence
        command = [str(kiln), *map(str, arguments)]
        if workspace_arg:
            command += ["--workspace", str(workspace)]
        command += ["--json"]
        result = subprocess.run(command, capture_output=True, text=True, timeout=45)
        evidence = {"argv": command, "code": result.returncode,
                    "stdout": result.stdout, "stderr": result.stderr}
        (root / f"command-{number:03}.json").write_text(json.dumps(evidence, indent=2))
        if result.returncode:
            if allow_error:
                return result
            raise RuntimeError(f"command {number} failed: {result.stderr}")
        return json.loads(result.stdout)

    def wait_for(run, predicate):
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            job = cli("jobs", "status", run)
            if predicate(job):
                return job
            if job["state"] == "failed":
                raise RuntimeError(f"job failed: {job}")
            time.sleep(0.1)
        raise TimeoutError(f"job {run} did not reach the requested state")

    def mutate(action, run, request_id):
        # Commits race status reads. Retry only a diagnosed stale revision,
        # with a new key; an uncertain reply must keep its key and revision.
        for attempt in range(30):
            job = cli("jobs", "status", run)
            result = cli("jobs", action, run, "--expected-revision", job["revision"],
                         "--request-id", f"{request_id}-{attempt}", allow_error=True)
            if isinstance(result, dict):
                return result
            if "REVISION" not in result.stderr.upper():
                raise RuntimeError(result.stderr)
        raise RuntimeError("revision kept changing during mutation")

    def pages(command, run, *filters):
        cursor = None
        seen = set()
        rows = []
        while True:
            arguments = ["jobs", command, run, *filters, "--page-size", "3"]
            if cursor is not None:
                arguments += ["--cursor", cursor]
            page = cli(*arguments)
            rows.extend(page["rows"])
            cursor = page["next_cursor"]
            if cursor is None:
                return rows, page
            assert cursor not in seen, "cursor repeated"
            seen.add(cursor)

    def replay(run, config, offset):
        operation = cli("jobs", "replay", run, "--config-id", config,
                        "--game-index", "0", "--choice-offset", offset)
        deadline = time.monotonic() + 15
        while operation["status"] == "running" and time.monotonic() < deadline:
            time.sleep(0.05)
            operation = cli("jobs", "operation", operation["operation_id"])
        assert operation["status"] == "complete", operation
        return operation["view"]

    def disconnect_mcp(run):
        # Exercise the actual managed stdio bridge without a terminal agent or
        # credentials. Stdout must contain protocol JSON only.
        with (root / "mcp.stderr").open("w") as diagnostics:
            process = subprocess.Popen([str(kiln), "mcp", "serve", "--managed",
                                        "--workdir", str(workspace), "--db", str(db)],
                                       stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                       stderr=diagnostics, text=True)
            transcript = []
            try:
                def send(value, response_id=None):
                    transcript.append({"sent": value})
                    process.stdin.write(json.dumps(value) + "\n")
                    process.stdin.flush()
                    if response_id is None:
                        return None
                    deadline = time.monotonic() + 15
                    with selectors.DefaultSelector() as selector:
                        selector.register(process.stdout, selectors.EVENT_READ)
                        while time.monotonic() < deadline:
                            if not selector.select(timeout=0.1):
                                continue
                            line = process.stdout.readline()
                            if not line:
                                raise RuntimeError("MCP adapter closed stdout")
                            message = json.loads(line)
                            transcript.append({"received": message})
                            if message.get("id") == response_id:
                                assert "error" not in message, message
                                return message["result"]
                    raise TimeoutError("MCP adapter did not answer")
                send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                    "protocolVersion": "2025-06-18", "capabilities": {},
                    "clientInfo": {"name": "kiln-local-smoke", "version": "1"}}}, 1)
                send({"jsonrpc": "2.0", "method": "notifications/initialized"})
                response = send({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
                    "name": "kiln_workspace_call", "arguments": {"request": {
                        "protocol": "kiln-workspace/1", "request_id": "mcp-smoke-status",
                        "method": "jobs.get", "params": {"run_id": run}}}}}, 2)
                assert not response.get("isError"), response
                payload = json.loads("".join(c.get("text", "") for c in response["content"]))
                assert payload["run_id"] == run
                return int(payload["committed_games"])
            finally:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=5)
                (root / "mcp-transcript.json").write_text(json.dumps(transcript, indent=2))

    def spec_file(name, games):
        path = root / (name + ".json")
        value = {
            "spec": "kiln-spec/1", "name": name, "mode": "pod", "games": games,
            "seed": 2026, "seating": "fixed",
            "limits": {"coverage": "allow", "max_turns": 3, "max_decisions": 2000},
            "decks": [{"id": name, "source": {"file": str(root / "deck.txt")}}
                      for name in ("a", "b")],
            "policies": {"default": {"kind": "passive"}},
            "metrics": {"decision_stats": True, "per_card": {"enabled": True, "min_samples": 1},
                        "mana": True, "interaction": True},
        }
        path.write_text(json.dumps(value))
        return path

    shutil.copyfile(deck, root / "deck.txt")
    short = spec_file("smoke-short", 8)
    long = spec_file("smoke-lifecycle", 128)
    running = False
    checks = []
    try:
        running = True
        with concurrent.futures.ThreadPoolExecutor(max_workers=2) as launchers:
            first_service, competitor = list(launchers.map(
                lambda _: cli("service", "start", "--db", db, "--worker-budget", "2"), range(2)))
        assert first_service["service_epoch"] == competitor["service_epoch"]
        assert cli("service", "start", "--db", db)["service_epoch"] == first_service["service_epoch"]
        submitted = cli("sim", "submit", short, "--request-id", "short", "--workers", "1")
        assert cli("sim", "submit", short, "--request-id", "short", "--workers", "1") == submitted
        run = submitted["run_id"]
        complete = wait_for(run, lambda j: j["state"] == "complete" and j["report_status"] == "ready")
        assert complete["committed_games"] == complete["planned_games"] == "8"
        checks.append("racing autostarts, detached completion, owner reconnect and durable submission deduplication")
        stale = cli("jobs", "pause", run, "--expected-revision", "1",
                    "--request-id", "deliberately-stale", allow_error=True)
        assert isinstance(stale, subprocess.CompletedProcess) and not stale.stdout
        error = json.loads(stale.stderr.strip().splitlines()[-1])["error"]
        assert error["code"] == "REVISION_CONFLICT" and error["current_revision"] == complete["revision"]
        checks.append("structured CLI conflict errors preserve current revision without mutation")
        games, game_page = pages("games", run)
        assert len(games) == int(game_page["total"]) == 8
        assert len({json.dumps(g["key"], sort_keys=True) for g in games}) == 8
        config = games[0]["key"]["config_id"]
        log_args = ("--config-id", config, "--game-index", "0")
        logs, log_page = pages("logs", run, *log_args)
        assert logs and len({row["row_id"] for row in logs}) == len(logs)
        assert len(logs) == int(log_page["total"])
        assert {row["category"] for row in logs} == {"engine", "decision"}
        # Another reader always starts at its own first row.
        again = cli("jobs", "logs", run, *log_args, "--page-size", "1")
        assert again["rows"][0] == logs[0]
        checks.append("complete game/log pagination and independent readers")
        step = "Upkeep"
        expected = [row for row in logs if row["step"] == step]
        assert expected
        filtered, step_page = pages("logs", run, *log_args, "--step", step)
        assert filtered == expected and int(step_page["total"]) == len(expected)
        turn = expected[0]["turn"]
        combined, _ = pages("logs", run, *log_args, "--step", step,
                            "--min-turn", str(turn), "--max-turn", str(turn))
        assert combined and all(row["step"] == step and row["turn"] == turn for row in combined)
        step_first = cli("jobs", "logs", run, *log_args, "--step", step, "--page-size", "1")
        assert step_first["next_cursor"]
        stale_step = cli("jobs", "logs", run, *log_args, "--step", "Draw",
                         "--cursor", step_first["next_cursor"], allow_error=True)
        assert isinstance(stale_step, subprocess.CompletedProcess)
        assert json.loads(stale_step.stderr.strip().splitlines()[-1])["error"]["code"] == "CURSOR_EXPIRED"
        checks.append("exact step CLI paging, combined turn filters and changed-filter cursor rejection")
        chart = cli("jobs", "chart", run, "--config-id", config, "--kind", "outcome_counts")
        assert chart["availability"] == "available" and chart["completeness"] == "final"
        assert sum(int(p["count"]) for p in chart["points"]) == 8
        report = cli("jobs", "report", run)
        assert report["configs"][0]["capped"]["k"] == "8"
        assert all(d["win"]["value"] is None for d in report["configs"][0]["deck_win_rates"])
        progress = cli("jobs", "progress", run)
        counts = [int(p["committed_games"]) for p in progress["samples"]]
        assert counts == sorted(counts) and counts[-1] == 8
        checks.append("chart denominators, all-capped null estimates and progress history")
        setup_view = replay(run, config, "0")
        final_view = replay(run, config, games[0]["decisions"])
        original_replay = json.loads((workspace / "runs" / run / "games" / config / "0" / "replay.json").read_text())
        assert final_view["state_hash"] == f"{original_replay['final_hash']:016x}"
        assert setup_view["choice_offset"] == "0" and final_view["choice_offset"] == games[0]["decisions"]
        assert cli("jobs", "status", run)["committed_games"] == "8"
        checks.append("asynchronous original-choice setup/final board seeks without new observations")
        export_path = root / "owner-artifact-export"
        export_args = ("jobs", "export", run, "--expected-revision", complete["revision"],
                       "--request-id", "durable-export", "--reports", "--output", export_path)
        exported = cli(*export_args)
        deadline = time.monotonic() + 30
        while exported["status"] == "running" and time.monotonic() < deadline:
            time.sleep(0.05)
            exported = cli("jobs", "operation", exported["operation_id"])
        assert exported["status"] == "complete", exported
        assert exported["games"] == "8"
        inventory = (export_path / "inventory.jsonl").read_bytes()
        manifest = json.loads((export_path / "export.json").read_text())
        assert hashlib.sha256(inventory).hexdigest() == manifest["result"]["inventory_sha256"]
        for line in inventory.splitlines():
            entry = json.loads(line)
            data = (export_path / entry["path"]).read_bytes()
            assert str(len(data)) == entry["digest"]["bytes"]
            assert hashlib.sha256(data).hexdigest() == entry["digest"]["sha256"]
        assert cli(*export_args) == exported
        conflict = cli("jobs", "export", run, "--expected-revision", complete["revision"],
                       "--request-id", "durable-export", "--output", root / "different-export",
                       allow_error=True)
        assert not isinstance(conflict, dict) and "IDEMPOTENCY_CONFLICT" in conflict.stderr
        submitted_long = cli("sim", "submit", long, "--request-id", "lifecycle", "--workers", "1")
        live = submitted_long["run_id"]
        wait_for(live, lambda j: j["state"] == "running" and int(j["committed_games"]) >= 1)
        observed = disconnect_mcp(live)
        wait_for(live, lambda j: int(j["committed_games"]) > observed)
        checks.append("actual MCP stdio observation and job survival after adapter termination")
        mutate("pause", live, "pause")
        paused = wait_for(live, lambda j: j["state"] == "paused")
        # All resume inputs must come from the registry, after the file is gone.
        (root / "deck.txt").unlink()
        cli("service", "stop")
        running = False
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            result = cli("service", "status", allow_error=True)
            if not isinstance(result, dict):
                break
            time.sleep(0.1)
        else:
            raise TimeoutError("service did not stop")
        second_service = cli("service", "start", "--db", db, "--worker-budget", "2")
        running = True
        assert second_service["service_epoch"] != first_service["service_epoch"]
        assert cli("jobs", "operation", exported["operation_id"]) == exported
        assert cli(*export_args) == exported
        checks.append("owner artifact CLI export, complete checksummed inventory, durable same-key recovery across service restart")
        assert cli("jobs", "status", live)["committed_games"] == paused["committed_games"]
        mutate("resume", live, "resume")
        wait_for(live, lambda j: int(j["committed_games"]) > int(paused["committed_games"]))
        mutate("cancel", live, "cancel")
        cancelled = wait_for(live, lambda j: j["state"] == "cancelled")
        assert int(cancelled["committed_games"]) < 128
        checks.append("pause/drain, service restart, frozen-input resume and cooperative cancellation")
        cli("service", "stop")
        running = False
        # Stop acknowledges intent before the ownership lock is released.
        deadline = time.monotonic() + 15
        destination = root / "export"
        while True:
            exported = cli("workspace", "export-inputs", run, "--output", destination, allow_error=True)
            if isinstance(exported, dict):
                break
            # The exclusive local CLI prints the typed error's message, while
            # service adapters include its protocol code.
            busy = ("WORKSPACE_BUSY" in exported.stderr.upper()
                    or "another process owns this workspace" in exported.stderr)
            if not busy or time.monotonic() >= deadline:
                raise RuntimeError(exported.stderr)
            time.sleep(0.1)
        relocated = root / "relocated"
        shutil.move(destination, relocated)
        verified = cli("workspace", "verify-inputs", relocated, workspace_arg=False)
        assert verified == exported
        ready_lines = [line for line in (workspace / ".kiln" / "service.log").read_text().splitlines()
                       if "kiln service: ready for workspace" in line]
        assert len(ready_lines) == 2, "a losing startup child created an unexpected extra service epoch"
        marker = workspace / "runs" / run / "workspace-run.json"
        metadata = json.loads(marker.read_text())
        assert metadata["input_hash"] == complete["input_hash"]
        checks.append("exclusive export, relocation verification and managed identity metadata")
        summary = {"checks": checks, "completed_run": run, "cancelled_run": live,
                   "log_rows_first_game": len(logs), "binary_sha256": hashlib.sha256(kiln.read_bytes()).hexdigest()}
        (root / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
        print(json.dumps(summary, indent=2))
    finally:
        if running:
            cli("service", "stop", allow_error=True)


if __name__ == "__main__":
    main()
