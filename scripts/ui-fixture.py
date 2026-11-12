#!/usr/bin/env python3
"""Launch a disposable native fixture with SSH replaced by a local agent bridge.

No network or real home is used. The fake host scales displayed byte counts by
100,000 for visual cell-bar testing, while the real agent still owns all plans
and operates only on generated files. Create ROOT/slow to delay scan frames.
"""

import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import threading
import time

REPO = Path(__file__).resolve().parent.parent


def proxy(config_path):
    config = json.loads(Path(config_path).read_text())
    root = Path(config["root"])
    home = root / "remote"
    env = os.environ.copy()
    env.update(HOME=str(home), TMPDIR=str(root / "tmp"),
               CARGO_HOME=str(home / ".cargo"), RUSTUP_HOME=str(home / ".rustup"),
               GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_SYSTEM="/dev/null")
    env["PATH"] += ":/usr/sbin:/sbin"
    env.pop("CARGO_TARGET_DIR", None)
    agent = subprocess.Popen([str(REPO / "target/debug/rdisk-agent"), "--serve",
                              "--home", str(home), "--state", str(home / ".state"),
                              "--trash", str(home / ".Trash")], env=env,
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

    def requests():
        try:
            for line in sys.stdin:
                request = json.loads(line)
                if request.get("request") == "scan":
                    boundary = Path(request["data"]["root"]).resolve()
                    if not boundary.is_relative_to(home.resolve()):
                        agent.terminate()
                        return
                agent.stdin.write(line)
                agent.stdin.flush()
        finally:
            agent.stdin.close()

    def scale(value):
        if isinstance(value, dict):
            for key, child in value.items():
                if key in ("bytes", "trashed", "freed") and isinstance(child, int):
                    value[key] = child * 100_000
                else:
                    scale(child)
        elif isinstance(value, list):
            for child in value:
                scale(child)

    threading.Thread(target=requests, daemon=True).start()
    # lsof must report this exact fixture path as in use during clean.
    held = open(home / "Library/Logs/in-use.log", "rb")
    try:
        for line in agent.stdout:
            response = json.loads(line)
            if response.get("response") == "volumes":
                response["data"] = [{"mount": str(home), "name": "Build SSD",
                                     "kind": "Ssd", "capacity": 500_000_000_000,
                                     "free": 50_700_000_000, "external": False,
                                     "removable": False}]
            if response.get("response") == "scan" and (root / "slow").exists():
                time.sleep(0.6)
            scale(response)
            print(json.dumps(response), flush=True)
    except BrokenPipeError:
        pass
    finally:
        held.close()
        agent.terminate()
        agent.wait(timeout=5)


def write(path, data=b"x" * 8192):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def seed(home):
    files = {"projects/rake/Cargo.toml": b"[package]\nname='fixture'\nversion='0.1.0'\n",
             "projects/rake/src/main.rs": b"fn main() {}\n",
             "projects/rake/target/debug/app": b"r" * 40960,
             "projects/web/package.json": b"{}",
             "projects/web/src/index.js": b"export {};",
             "projects/web/node_modules/fixture/index.js": b"j" * 65536,
             "projects/web/.next/cache/build": b"n" * 32768,
             "projects/Orbit/Package.swift": b"// fixture",
             "projects/Orbit/Sources/main.swift": b"print(1)",
             "projects/Orbit/.build/debug/app": b"s" * 24576,
             "projects/Orbit/Pods/fixture/lib": b"p" * 16384,
             ".npm/_cacache/content": b"p" * 32768,
             ".codex/sessions/2020/rollout.jsonl": b"history\n" * 1024,
             "Library/Caches/Browser/cache": b"c" * 24576,
             "Library/Logs/old.log": b"l" * 16384,
             "Library/Logs/in-use.log": b"l" * 8192,
             "Downloads/installer.dmg": b"i" * 24576}
    for name, data in files.items():
        write(home / name, data)
    ages = {"rake": 2 * 365, "web": 5 * 30, "Orbit": 40}
    for project, days in ages.items():
        for path in (home / "projects" / project).rglob("*"):
            stamp = time.time() - days * 86400
            os.utime(path, (stamp, stamp))
    old = time.time() - 90 * 86400
    os.utime(home / ".codex/sessions/2020/rollout.jsonl", (old, old))


def launch():
    root = Path(tempfile.mkdtemp(prefix="rdisk-layout-a-"))
    for name in ("local", "remote", "bin", "tmp"):
        (root / name).mkdir()
    seed(root / "local")
    seed(root / "remote")
    env = os.environ.copy()
    env.update(GIT_AUTHOR_DATE="2024-01-01T00:00:00Z",
               GIT_COMMITTER_DATE="2024-01-01T00:00:00Z",
               GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_SYSTEM="/dev/null")
    main = root / "remote/projects/git-main"
    main.mkdir()
    def git(*args):
        subprocess.run(["/usr/bin/git", "-C", str(main), *args], check=True,
                       env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    git("init", "-b", "main")
    write(main / "README", b"merged worktree\n" * 65536)
    git("add", ".")
    git("-c", "user.name=Fixture", "-c", "user.email=fixture@localhost",
        "commit", "-m", "Fixture")
    git("worktree", "add", "-b", "merged", str(root / "remote/projects/merged-worktree"))
    config = root / "fixture.json"
    config.write_text(json.dumps({"root": str(root)}))
    ssh = root / "bin/ssh"
    ssh.write_text("#!/bin/sh\nexec " + shlex.join([sys.executable, str(Path(__file__).resolve()),
                                                   "--proxy", str(config)]) + "\n")
    ssh.chmod(0o700)
    # These probes must never contact the user's daemons or toolchain inventory.
    for name in ("docker", "rustup", "xcrun", "pnpm", "uv"):
        path = root / "bin" / name
        path.write_text("#!/bin/sh\nexit 1\n")
        path.chmod(0o700)
    env.update(RDISK_HOME=str(root / "local"), RAKE_DEV_CONTROL="1",
               PATH=f"{root / 'bin'}:/usr/bin:/bin", TMPDIR=str(root / "tmp"))
    env["PATH"] += ":/usr/sbin:/sbin"
    env.pop("CARGO_TARGET_DIR", None)
    log = open(root / "native.log", "w")
    app = subprocess.Popen([str(REPO / "dist/0/rdisk.app/Contents/MacOS/rdisk")],
                           env=env, stdout=log, stderr=subprocess.STDOUT,
                           start_new_session=True)
    config.write_text(json.dumps({"root": str(root), "pid": app.pid}, indent=2))
    print(config)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--proxy":
        proxy(sys.argv[2])
    else:
        launch()
