#!/usr/bin/env python3
"""Profile live refreshes against a disposable fixture. Never sends Clean or Undo.

Run on either host: python3 scripts/profile-events.py /path/to/rdisk-agent
The only mutations are inside the temporary home this script creates.
"""

import argparse
import json
import os
from pathlib import Path
import selectors
import shutil
import subprocess
import tempfile
import time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("agent")
parser.add_argument("--discovery-dirs", type=int, default=0,
                    help="add unrelated shallow directories, each containing 200 files")
configuration = parser.parse_args()


def seed(project, old):
    (project / "src/nested").mkdir(parents=True)
    (project / "target").mkdir()
    for name in ("Cargo.toml", "src/nested/main.rs"):
        path = project / name
        path.write_text("fixture")
        os.utime(path, (old, old))
    for number in range(40):
        (project / "target" / str(number)).write_bytes(b"x" * 4096)


with tempfile.TemporaryDirectory(prefix="rdisk-live-fixture-") as directory:
    fixture = Path(directory).resolve()
    home = fixture / "home"
    old = int(time.time()) - 60 * 86400
    for number in range(100):
        seed(home / "a/b" / f"p{number:03}", old)
    for number in range(configuration.discovery_dirs):
        branch = home / "discovery" / f"branch{number:03}"
        branch.mkdir(parents=True)
        for index in range(200):
            (branch / str(index)).touch()
    (home / "tmp").mkdir()
    (home / ".gitignore").write_text("target/\n.local/\ntmp/\ndiscovery/\n")
    environment = {**os.environ, "HOME": str(home), "TMPDIR": str(home / "tmp"),
                   "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_SYSTEM": "/dev/null"}
    commit_environment = {**environment, "GIT_AUTHOR_DATE": f"{old} +0000",
                          "GIT_COMMITTER_DATE": f"{old} +0000"}
    for args in (["init", "-b", "main"], ["add", "."], ["commit", "-m", "fixture"]):
        subprocess.run(["git", "-C", str(home), "-c", "core.hooksPath=/dev/null",
                        "-c", "commit.gpgsign=false", "-c", "user.name=Fixture",
                        "-c", "user.email=fixture@localhost", *args],
                       env=commit_environment, check=True, stdout=subprocess.DEVNULL,
                       stderr=subprocess.PIPE)
    diagnostics = tempfile.TemporaryFile()
    agent = subprocess.Popen(
        [configuration.agent, "--serve", "--profile", "--home", str(home),
         "--state", str(home / ".local/state/rdisk"), "--trash", str(fixture / "trash")],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=diagnostics, bufsize=0,
        env=environment,
    )
    selector = selectors.DefaultSelector()
    selector.register(agent.stdout, selectors.EVENT_READ)
    buffer = b""

    def request(command, args=None):
        global buffer
        frame = {"command": command}
        if args is not None:
            frame["args"] = args
        started = time.perf_counter()
        agent.stdin.write((json.dumps(frame) + "\n").encode())
        agent.stdin.flush()
        frames = []
        deadline = started + 30
        while True:
            while b"\n" not in buffer:
                if time.perf_counter() >= deadline:
                    raise TimeoutError(command)
                if selector.select(0.1):
                    chunk = os.read(agent.stdout.fileno(), 65536)
                    if not chunk:
                        raise RuntimeError("agent closed before Ready")
                    buffer += chunk
            line, buffer = buffer.split(b"\n", 1)
            response = json.loads(line)
            if response["response"] == "error":
                raise RuntimeError(response["data"])
            if response["response"] == "ready":
                return frames, time.perf_counter() - started
            frames.append(response)

    rows = []
    items = []

    def result(frames):
        return next((r["data"] for r in frames if r["response"] == "results"), None)

    def refresh(label, check):
        global items
        started = time.perf_counter()
        deadline = started + 10
        while time.perf_counter() < deadline:
            frames, elapsed = request("refresh")
            current = result(frames)
            if current is not None and check(current):
                items = current
                rows.append({"step": label, "request_s": elapsed,
                             "event_to_result_s": time.perf_counter() - started,
                             "items": len(items), "bytes": sum(i["bytes"] for i in items)})
                return
            time.sleep(0.02)
        raise AssertionError(f"refresh did not observe {label}")

    def idle(label):
        global items
        deadline = time.perf_counter() + 10
        quiet_since = None
        settled = 0
        while time.perf_counter() < deadline:
            frames, elapsed = request("refresh")
            current = result(frames)
            if current is None:
                if quiet_since is None:
                    quiet_since = time.perf_counter()
                if time.perf_counter() - quiet_since >= 0.5:
                    rows.append({"step": label, "request_s": elapsed,
                                 "quiet_window_s": 0.5, "settling_refreshes": settled})
                    return
            else:
                items = current
                settled += 1
                quiet_since = None
            time.sleep(0.05)
        raise AssertionError("own cache or probe writes prevent the scanner becoming idle")

    failure = None
    try:
        frames, elapsed = request("scan", {"root": str(home), "stale_days": 30})
        items = result(frames)
        assert len(items) == 100 and all(i["stale"] for i in items)
        rows.append({"step": "initial", "request_s": elapsed, "items": len(items)})
        idle("idle")
        source_project = home / "a/b/p002"
        (source_project / "src/nested/main.rs").write_text("recent edit")
        refresh("nested-source", lambda current: any(
            i["path"] == str(source_project / "target") and not i["stale"] for i in current))
        before = sum(i["bytes"] for i in items)
        (source_project / "target/new").write_bytes(b"x" * 65536)
        refresh("output-growth", lambda current: sum(i["bytes"] for i in current) > before)
        (home / "a/b/p004").rename(home / "a/b/renamed")
        refresh("rename", lambda current: any("/renamed/target" in i["path"] for i in current))
        shutil.rmtree(home / "a/b/p006")
        refresh("delete", lambda current: len(current) == 99)
        seed(home / "a/b/new-project", old)
        refresh("new-project", lambda current: len(current) == 100)
        frames, elapsed = request("plan")
        plan = next(r["data"] for r in frames if r["response"] == "plan")
        assert all(i["path"] != str(source_project / "target") for i in plan["items"])
        rows.append({"step": "fresh-dry-run", "request_s": elapsed,
                     "items": len(plan["items"])})
        idle("idle-after-dry-run")
    except Exception as error:
        failure = repr(error)
    finally:
        agent.stdin.close()
        try:
            agent.wait(timeout=10)
        except subprocess.TimeoutExpired:
            agent.terminate()
            agent.wait(timeout=5)
        selector.close()
    diagnostics.seek(0)
    lines = diagnostics.read().decode().splitlines()
    profiles = [json.loads(line[14:]) for line in lines if line.startswith("RDISK_PROFILE ")]
    index = [json.loads(line[12:]) for line in lines if line.startswith("RDISK_INDEX ")]
    print(json.dumps({"scope": "disposable generated fixture; no Clean/Undo", "rows": rows,
                      "profiles": profiles, "index": index, "process_exit": agent.returncode,
                      "error": failure}, indent=2))
    if failure:
        raise SystemExit(1)
