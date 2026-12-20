#!/usr/bin/env bash
# Read-only scan benchmark for rdisk vs du/gdu on the real $HOME.
# Never deletes anything: rdisk scan/plan are read-only; plan state is
# redirected to a temp dir. Usage: scripts/bench.sh [output-dir]
set -euo pipefail

export RDISK_BIN="${RDISK_BIN:-/tmp/rdisk-bench-target/release/rdisk}"
export RUNS="${RUNS:-3}"
export OUT_DIR="${1:-/tmp/rdisk-bench-$(date +%Y%m%d-%H%M%S)}"
mkdir -p "$OUT_DIR"

python3 - <<'PY'
import json, os, platform, shutil, statistics, subprocess, sys, tempfile, time

rdisk = os.environ["RDISK_BIN"]
runs = int(os.environ["RUNS"])
home = os.path.expanduser("~")
out = os.environ["OUT_DIR"]

def sh(cmd):
    return subprocess.run(cmd, capture_output=True, text=True).stdout.strip()

def item_bytes(action):
    # CleanAction serializes as "Inspect" | "Trash" | {"Tool": ...}
    return 0 if action == "Inspect" else 1

results = []

def bench(name, argv, parse=None, fresh_state=False):
    times, last_out, last_err = [], "", ""
    for i in range(runs):
        env = dict(os.environ)
        state_args = []
        if fresh_state:
            sd = tempfile.mkdtemp(prefix="rdisk-bench-state-")
            os.makedirs(os.path.join(sd, "trash"), exist_ok=True)
            state_args = ["--state", sd, "--trash", os.path.join(sd, "trash")]
        cmd = argv + state_args
        t0 = time.perf_counter()
        p = subprocess.run(cmd, capture_output=True)
        dt = time.perf_counter() - t0
        times.append(dt)
        last_out, last_err = p.stdout, p.stderr
        if p.returncode != 0:
            print(f"[{name}] run {i+1} FAILED rc={p.returncode}: {p.stderr.decode()[:400]}", file=sys.stderr)
    med = statistics.median(times)
    entry = {"name": name, "median_s": med, "all_s": times, "rc_last": p.returncode}
    if parse:
        try:
            entry.update(parse(last_out))
        except Exception as e:
            entry["parse_error"] = str(e)
            open(os.path.join(out, name.replace(" ", "_") + ".stdout"), "wb").write(last_out)
            open(os.path.join(out, name.replace(" ", "_") + ".stderr"), "wb").write(last_err)
    results.append(entry)
    print(f"done: {name} median={med:.1f}s runs={[round(t,1) for t in times]}", file=sys.stderr)

def parse_scan(stdout):
    items = json.loads(stdout)
    total = sum(i.get("bytes", 0) for i in items)
    cleanable = sum(i.get("bytes", 0) for i in items if item_bytes(i.get("action")) )
    return {"items": len(items), "bytes_total": total, "bytes_cleanable": cleanable}

def parse_plan(stdout):
    plan = json.loads(stdout)
    return {"items": len(plan.get("items", [])), "bytes_cleanable": plan.get("bytes", 0),
            "skipped": len(plan.get("skipped", []))}

benches = [
    ("rdisk scan (CLI)", [rdisk, "scan", "--root", home, "--home", home], parse_scan, False),
    ("rdisk plan --mode quick", [rdisk, "plan", "--root", home, "--home", home, "--mode", "quick", "--json"], parse_plan, True),
    ("rdisk plan --mode deep", [rdisk, "plan", "--root", home, "--home", home, "--mode", "deep", "--json"], parse_plan, True),
    ("du -sh", ["du", "-sh", home], None, False),
]
if shutil.which("gdu"):
    benches.append(("gdu -sh", ["gdu", "-sh", home], None, False))
if shutil.which("dust"):
    benches.append(("dust", ["dust", home], None, False))
if shutil.which("ncdu"):
    benches.append(("ncdu -o", ["ncdu", "-o", os.path.join(out, "ncdu.json"), home], None, False))

for name, argv, parse, fs in benches:
    bench(name, argv, parse, fs)

# Save raw outputs of the last rdisk scan for inspection.
scan_out = os.path.join(out, "rdisk-scan-last.json")
if os.path.exists(rdisk):
    p = subprocess.run([rdisk, "scan", "--root", home, "--home", home], capture_output=True)
    open(scan_out, "wb").write(p.stdout)
    open(scan_out + ".stderr", "wb").write(p.stderr)

cpu = sh(["sysctl", "-n", "machdep.cpu.brand_string"])
mem = sh(["sysctl", "-n", "hw.memsize"])
df = sh(["df", "-h", home]).splitlines()[-1] if sh(["df", "-h", home]) else ""
load = sh(["sysctl", "-n", "vm.loadavg"]).strip("{} ")
rustc = len(subprocess.run(["pgrep", "-f", "rustc|cargo"], capture_output=True, text=True).stdout.split())

print("\n## Machine")
print(f"- CPU: {cpu} ({os.cpu_count()} logical cores)")
print(f"- RAM: {int(mem)//2**30} GiB")
print(f"- Home fs: {df}")
print(f"- Load avg at bench start: {load}; cargo/rustc processes: {rustc}")
print(f"- Runs per tool: {runs}; home: {home}")
print("\n## Results (median of %d runs)" % runs)
print("| Tool | Median (s) | Items | Reclaimable | Notes |")
print("|---|---|---|---|---|")
for e in results:
    rec = ""
    if "bytes_cleanable" in e:
        rec = f"{e['bytes_cleanable']/1e9:.1f} GB ({e.get('items','?')} items)"
    elif "bytes_total" in e:
        rec = f"total {e['bytes_total']/1e9:.1f} GB ({e.get('items','?')} items)"
    note = e.get("parse_error", "")
    print(f"| {e['name']} | {e['median_s']:.1f} | {e.get('items','-')} | {rec} | {note} |")
print(f"\nRaw JSON: {out}")
PY
