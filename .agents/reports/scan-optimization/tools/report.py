#!/usr/bin/env python3
"""Rebuild the aggregate report after the recorded headless runs finish."""
import hashlib
import json
import re
import statistics
from pathlib import Path

base = Path(__file__).resolve().parents[1]
repo = base.parents[2]
measurements = []
for path in sorted(base.glob('*/results.json')):
    match = re.fullmatch(r'(.+)-(local|devbox)-(system|fixture)-t(\d+)', path.parent.name)
    if not match:
        continue
    data = json.loads(path.read_text())
    build_path = path.parent / 'build.json'
    build = json.loads(build_path.read_text()) if build_path.exists() else {}
    stage, host, scope, threads = match.groups()
    measurements.append({
        'label': path.parent.name, 'stage': stage, 'host': host, 'scope': scope,
        'threads': int(threads), 'binary_sha256': build.get('binary_sha256'),
        'runs': [{key: run.get(key) for key in (
            'run', 'completed', 'scanner_elapsed_ms', 'ready_s', 'first_cached_s',
            'first_found_s', 'first_sized_s', 'sized', 'warnings', 'items', 'bytes',
            'result_digest', 'timed_out_s')} for run in data['runs']],
        'profiles': [{key: profile.get(key) for key in ('wall_ms', 'status', 'phases', 'entries')}
                     for profile in data.get('profiles', [])],
        'index': [{key: index.get(key) for key in ('mode', 'watching', 'partial',
                  'covered_scopes', 'lost_events', 'dirty_paths', 'cached_branches', 'cached_items')}
                  for index in data.get('index', [])],
    })

def find(stage, host, scope='system', threads=8):
    return next((row for row in measurements if (row['stage'], row['host'], row['scope'], row['threads'])
                 == (stage, host, scope, threads)), None)

final = {host: find('16-production', host) for host in ('local', 'devbox')}
assert all(row and len(row['runs']) == 3 and all(run['completed'] for run in row['runs'])
           for row in final.values()), 'Wait for both production runs to complete'

agents = {path.parent.name: hashlib.sha256(path.read_bytes()).hexdigest()
          for path in (repo / 'assets/agents').glob('*/rdisk-agent')}
assert agents['aarch64-apple-darwin'] == final['local']['binary_sha256']
assert agents['x86_64-unknown-linux-musl'] == final['devbox']['binary_sha256']
check_log = (base / 'verification/check.log').read_text()
summary = {'date': '2026-11-13', 'measurements': measurements, 'final': final,
           'agent_sha256': agents,
           'verification': {'tests_passed': sum(map(int, re.findall(r'test result: ok\. (\d+) passed', check_log))),
                            'check_script': './scripts/check.sh', 'rust': '1.98.0',
                            'desktop_ui_launched': False}}
(base / 'summary.json').write_text(json.dumps(summary, indent=2) + '\n')

def secs(run):
    if run.get('scanner_elapsed_ms') is not None:
        return f"{run['scanner_elapsed_ms']/1000:.3f}s"
    return f"capped {run.get('timed_out_s', 0):.0f}s ({run['sized']} sized)"

def describe(row):
    if not row:
        return '—'
    return ', '.join(secs(run) for run in row['runs'])

notes = [
 ('00-baseline', 'Instrumented baseline; no algorithm changes.'),
 ('01-age-pass', 'Reject recent trees immediately; fuse age and allocation passes for old trees.'),
 ('02-size-accounting', 'Sum single-link files directly; retain inode bookkeeping only for shared links.'),
 ('03-discovery', 'Filter unrelated regular files before full metadata queries.'),
 ('04-activity', 'Share source-directory observations and Git commit reads within each scan.'),
 ('05-index', 'First connection-owned native-watch/index prototype; later runs exposed invalidation problems.'),
 ('06-watch-diagnostics', 'Separate watcher coverage/loss from scan work; prototype lost its index during event storms.'),
 ('07-reconciliation', 'Coalesce large dirty sets and avoid immediately expiring long scans.'),
 ('08-watch-probe', 'Diagnostic cancellation after 8s confirmed the host inotify limit; not a throughput result.'),
 ('09-partial-watch', 'Initial partial registration still lost events; retained here as a failed experiment.'),
 ('10-native-scopes', 'Register smaller Linux scopes, preserving only complete coverage.'),
 ('11-worktrees', 'Check branch eligibility before an expensive worktree status walk.'),
 ('12-final', 'Replace quadratic snapshot assignment with ancestor lookup; instrument index/cache writes.'),
 ('13-clean-host', 'Remove our temporary SSH corpus before measuring the actual production scan scope.'),
 ('14-ordered', 'Use ordered overlap/invalidation lookup and fast bounded event collection.'),
 ('15-idle', 'Exclude owned cache/probe writes; demonstrate the cache-loop regression and fix.'),
 ('16-production', 'Final binaries: cache-loop fix, explicit-cancel behavior, no concurrent builds or fixture generation.'),
]
lines = ['# rdisk scan optimization — 2026-11-13', '',
 'Implemented faster discovery/accounting and connection-owned incremental scanning for local and SSH sessions. '
 'The desktop checks for changes every two seconds and retains existing rows while a refresh runs. '
 'The project inactivity policy remains 30 days. No desktop UI was launched.', '',
 '## Final production-scope measurements', '',
 'These are three consecutive scans in one agent session. Engine time includes watch setup, discovery, '
 'accounting, index commit, cache write, and streamed-event backpressure. Ready time also includes transport '
 'and the final result payload. The scope is the app’s selected volume boundary, home subtree, and OS temporary area; '
 'this is not a privileged walk of every system directory.', '',
 '| Host | Full reconciliation | Repeat scans | Ready times | Final items |',
 '| --- | ---: | --- | --- | ---: |']
for host, row in final.items():
    runs = row['runs']
    lines.append(f"| {'Mac' if host=='local' else 'devbox'} | {secs(runs[0])} | {', '.join(secs(run) for run in runs[1:])} | "
                 + ', '.join(f"{run['ready_s']:.3f}s" for run in runs) + f" | {runs[-1]['items']} |")
lines += ['',
 'The earlier instrumented Mac baseline was 107.730s. The earlier SSH run stopped after 180s with 3,282 sized items; '
 'a separate pre-optimization run also failed to finish within 600s. **Do not interpret those as a causal speedup ratio:** '
 'OS metadata caches warmed, files changed, Docker availability varied, and the build-artifact cleanup changed disk contents. '
 'Controlled fixtures, result digests, and operation counts provide the stronger evidence for individual changes.', '',
 '## Every measured stage', '',
 'Comma-separated times are individual runs, not averages. “Capped” means incomplete. '
 'All raw per-host traces remain in the workspace and are Git-ignored; this report and summary contain aggregates.', '',
 '| Stage | Change | Mac system | devbox system |', '| --- | --- | --- | --- |']
for stage, note in notes:
    lines.append(f"| {stage} | {note} | {describe(find(stage, 'local'))} | {describe(find(stage, 'devbox'))} |")
lines += ['', '## Controlled evidence', '',
 '- The fixed inventory fixture contains 250 candidates and 74,547,200 allocated bytes, including hardlinks. '
 'Every recorded completed version preserved its per-host item digest. The Mac baseline took 221ms; '
 'shared source/Git reads reached about 61–63ms, and indexed repeats reached about 18–38ms on the two hosts. '
 'These are warm-metadata fixture measurements, not cold-disk throughput.',
 '- The original HDD age pass visited 1,334,144 entries during its 180-second window. '
 'The fused/early-reject version visited about 5,000. Accepted old trees retain conservative allocated-block/hardlink accounting.',
 '- Single-link accounting did not demonstrate a wall-time improvement: the Mac full run stayed about 94s. '
 'It avoids maintaining an inode-map entry for every ordinary file.',
 '- Discovery filtering preserved filename-based manifests, toolchain pins, transcripts and installer matches; '
 'the regression fixture with 1,000 unrelated documents requires fewer than 10 explicit metadata queries.',
 '- Worktree probes previously began with status for all 207 devbox worktrees. After reordering, '
 'only one full status was necessary. Worktree worker-time fell from about 185s to 9.8s in the recorded warm runs. '
 'Every eligible worktree still receives a complete dirty/untracked/ignored check.',
 '- The 7,000-item overlap reservation accumulated about 5.6 worker-seconds before ordered lookup. '
 'Final overlap figures are included in the phase table below. Dirty-prefix lookup uses the same ordered-set approach.',
 '- A cache-inside-home idle regression failed before filtering owned writes and passed afterward. '
 'Cache temporary files and bounded subprocess spool directories no longer feed the background refresh loop.', '',
 '## Live-change fixture', '',
 'A separate isolated 100-project Git fixture exercises real native watchers, a cache inside the watched home, '
 'and Git spools inside the watched temporary area. It verifies source edits, byte growth, rename, removal, '
 'new projects, fresh dry-run selection, and an idle observation window after probes. '
 'The SSH harness runs on devbox itself, so these numbers exclude SSH round trips. The desktop polling interval '
 'can add up to two seconds before it notices a change.', '',
 '| Event | Mac request | Mac event→result | devbox request | devbox event→result |',
 '| --- | ---: | ---: | ---: | ---: |']
events = {}
for host in ('local', 'devbox'):
    events[host] = json.loads((base / f'events-{host}/results.json').read_text())
    assert events[host].get('error') is None
for step in ('initial', 'idle', 'nested-source', 'output-growth', 'rename', 'delete', 'new-project', 'fresh-dry-run', 'idle-after-dry-run'):
    values = []
    for host in ('local', 'devbox'):
        run = next(row for row in events[host]['rows'] if row['step'] == step)
        values += [f"{run['request_s']*1000:.2f}ms", f"{run['event_to_result_s']*1000:.2f}ms" if 'event_to_result_s' in run else '—']
    lines.append('| ' + step + ' | ' + ' | '.join(values) + ' |')
lines += ['', '## Final phase breakdown', '',
 'Worker-seconds are elapsed intervals accumulated across concurrent workers, including I/O and lock waits. '
 'They are not CPU seconds or percentages of total wall time. Watch setup, index commit and cache write are serial phases. '
 'This table uses each host’s last repeat.', '',
 '| Phase | Mac worker seconds | devbox worker seconds |', '| --- | ---: | ---: |']
phases = sorted(set().union(*(row['profiles'][-1]['phases'].keys() for row in final.values())))
for phase in phases:
    values = [final[host]['profiles'][-1]['phases'].get(phase, {}).get('worker_ms', 0)/1000 for host in ('local', 'devbox')]
    lines.append(f'| {phase} | {values[0]:.4f} | {values[1]:.4f} |')
lines += ['', '## Worker experiment and FFF decision', '',
 '| Workers | Mac fixture median | devbox fixture median |', '| ---: | ---: | ---: |']
for workers in (1,2,4,8):
    values=[]
    for host in ('local','devbox'):
        row=find('04-activity',host,'fixture',workers)
        values.append(f"{statistics.median(run['scanner_elapsed_ms'] for run in row['runs']):.0f}ms")
    lines.append(f"| {workers} | {' | '.join(values)} |")
lines += ['',
 'The separate 90-second HDD samples sized 92 items at one worker, 6,006 at four, and 6,658 at eight. '
 'Traversal order and warming differ, so they do not establish a universal disk-specific optimum. '
 'Retained the existing maximum of eight workers; `--scan-threads 1..64` supports explicit tuning.', '',
 'Evaluated FFF 0.11.0’s native Python wheel on the generated Mac corpus, with content indexing, mmap warmup, '
 'and watching disabled. Default indexing returned 3,301 of 21,451 files and zero generated-output files '
 '(about 38–42ms to index; warm glob about 0.17–0.22ms). A copied fixture with an ignore whitelist still returned '
 'only 9,350 files. Those times are **not equivalent to rdisk scanning**: FFF does not perform rdisk rule checks '
 'or allocated-block/hardlink accounting. Its non-Git inventory also excludes cache/dependency directories by design. '
 'Kept the native rdisk inventory; no FFF production dependency was added. '
 '[Pinned FFF exclusions](https://github.com/dmtrKovalenko/fff/blob/95fd777c2529fc7b4d7572dabff64cc07268f2c5/crates/fff-core/src/ignore.rs), '
 '[file record fields](https://github.com/dmtrKovalenko/fff/blob/95fd777c2529fc7b4d7572dabff64cc07268f2c5/crates/fff-core/src/types.rs).', '',
 '## Runtime boundaries and remaining limits', '',
 '- Each local/SSH connection owns its watcher and index. Persisted JSON is display-only after restart. '
 'No resident remote daemon or kernel setting was installed.',
 '- Native events invalidate changed scopes. Watch errors, event loss, changed inputs, cancellation, clock changes, '
 'and five-minute reconciliation discard or bypass reuse. Explicit cancellation disables automatic refresh until another explicit scan.',
 '- devbox has a 65,536 inotify-watch limit shared with other programs. Linux registration retains only complete scopes '
 'and fresh-scans uncovered folders. Unobserved nested changes there may wait for reconciliation. '
 'This prevents a claim of instantaneous, complete realtime coverage of the entire SSH host.',
 '- A new SSH session pays native registration cost before first results. Large result payloads and SSH transport '
 'also add seconds beyond engine time. Permission-denied and special-file paths remain excluded with warnings.',
 '- Cleanup plans and execution independently recheck identity, rules and fresh age eligibility. '
 'A source edit can remove stale preselection even when the output directory identity did not change. '
 'Mount, special-file, symlink and hardlink guards remain in force.',
 '- Live inventories changed during this session. Temporary fixture corpora were removed before the final production pass. '
 'The fixed Mac corpus remains under ignored `target/scan-fixture` for reproducibility. '
 'A disk-full build required `cargo clean --profile dev` (10.6GiB of generated artifacts); checks then used no debug symbols. '
 'No Clean/Undo request was sent to a real host.', '',
 '## Verification and reproduction', '',
 'Passed `./scripts/check.sh` with `CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0`: '
 'formatting, workspace/all-target/all-feature compilation, Clippy with warnings denied, tests and docs. '
 'Built release agents for Apple ARM64/Intel and Linux ARM64/x86-64 musl. No desktop UI was launched.', '',
 'The JSON protocol is revision 2 to negotiate Refresh support. Profiling stays on stderr: '
 '`RDISK_PROFILE` contains timings/counters; `RDISK_INDEX` records reuse and watcher state. '
 'Binary SHA-256 values identify the archived stage executables. A working-tree source hash taken at run time '
 'does not establish the source of an older archived binary.', '',
 '```sh',
 './scripts/build-agents.sh aarch64-apple-darwin x86_64-unknown-linux-musl',
 'python3 .agents/reports/scan-optimization/tools/profile-stage.py repeat --runs 3',
 'python3 .agents/reports/scan-optimization/tools/profile-stage.py repeat --host devbox --runs 3 --ssh-hostname YOUR_REACHABLE_HOSTNAME',
 'python3 scripts/profile-events.py assets/agents/aarch64-apple-darwin/rdisk-agent',
 '```', '',
 '`scripts/profile-scan.py` also accepts an arbitrary agent/SSH command after `--`, an optional `--root`, '
 'timeout, run count and output directory. `tools/seed-fixture.py NEW_EMPTY_DIRECTORY` recreates the inventory fixture. '
 'Raw reports include successful and unsuccessful experiments; see `summary.json` for sanitized comparisons.', '']
(base / 'README.md').write_text('\n'.join(lines))
print(json.dumps({host: [run['scanner_elapsed_ms']/1000 for run in row['runs']] for host,row in final.items()}))

chart_data = [{key: row[key] for key in ('stage','host','scope','threads','runs','profiles','index')}
              for row in measurements if row['threads'] == 8]
html = r'''<!doctype html><html><head><meta charset="utf-8"><style>
:root{font-family:var(--font-sans,system-ui);color:var(--foreground)}
body{margin:0;padding:0}*{box-sizing:border-box}p{line-height:1.5}.muted{color:var(--muted-foreground);font-size:12px}
.controls{display:flex;gap:12px;flex-wrap:wrap;margin:0 0 18px}.controls label{display:grid;gap:6px;font-size:12px;flex:1;min-width:130px}
select{font:inherit;color:var(--foreground);background:var(--secondary);border:1px solid var(--border);border-radius:var(--radius);padding:8px;max-width:100%}
h3{font-size:14px;font-weight:600;margin:0 0 8px}.legend{display:flex;gap:16px;font-size:12px;align-items:center}.dot{display:inline-block;width:9px;height:9px;border-radius:3px;margin-right:5px}
svg{width:100%;height:230px;display:block;overflow:visible}svg text{font-family:var(--font-sans,system-ui);font-size:12px;fill:var(--foreground)}
.phase{margin-top:14px;border-top:1px solid var(--border);padding-top:16px}.phase label{font-size:12px;display:flex;gap:10px;align-items:center;margin-bottom:14px}
.phase-row{display:grid;grid-template-columns:115px minmax(20px,1fr) 65px;gap:12px;align-items:center;margin:12px 0;font-size:12px}
.track{height:9px;background:var(--secondary);border-radius:4px;overflow:hidden}.fill{height:9px;background:var(--chart-3);border-radius:4px}.value{text-align:right;font-variant-numeric:tabular-nums}
.counters{font-size:12px;line-height:1.6;background:var(--card);padding:16px;border-radius:var(--radius);margin-top:18px}
@media(max-width:450px){.controls{gap:8px}.controls label{min-width:110px}.phase-row{grid-template-columns:105px 1fr 58px;gap:8px}svg text{font-size:13px}}
</style></head><body>
<div class="controls"><label>Host<select id="host"><option value="local">Mac</option><option value="devbox">devbox · SSH</option></select></label>
<label>Scope<select id="scope"><option value="system">Production scope</option><option value="fixture">Fixed fixture</option></select></label>
<label>Profile stage<select id="stage"></select></label></div>
<h3>Consecutive scan passes</h3><div class="legend"><span><i class="dot" style="background:var(--chart-1)"></i>Scan engine</span><span><i class="dot" style="background:var(--chart-2)"></i>Ready, including transport</span></div>
<svg id="times" viewBox="0 0 660 230" role="img" aria-label="Scan timings"></svg><p id="status" class="muted" aria-live="polite"></p>
<div class="phase"><h3>Where the work went</h3><label>Pass<select id="pass"></select></label><div id="phases"></div>
<p class="muted">Worker-seconds accumulate across concurrent workers, including I/O and waits. They are not percentages of wall time.</p></div>
<div id="counters" class="counters"></div><p class="muted">Live hosts and OS caches change. These runs do not establish a cold-disk speedup ratio. See the report for each experiment, controls and limitations.</p>
<script>
const data=__DATA__, $=id=>document.getElementById(id); let current;
const num=(n,d=2)=>Number(n||0).toLocaleString(undefined,{maximumFractionDigits:d,minimumFractionDigits:d});
function choices(){const previous=$('stage').value;const rows=data.filter(x=>x.host===$('host').value&&x.scope===$('scope').value);$('stage').replaceChildren(...rows.map(x=>new Option(x.stage,x.stage)));$('stage').value=rows.some(x=>x.stage===previous)?previous:(rows.some(x=>x.stage==='16-production')?'16-production':rows.at(-1)?.stage);draw();}
function draw(){current=data.find(x=>x.host===$('host').value&&x.scope===$('scope').value&&x.stage===$('stage').value);if(!current)return;
const runs=current.runs.slice(0,5),w=440,x=125,max=Math.max(0.01,...runs.flatMap(r=>[(r.scanner_elapsed_ms??r.timed_out_s*1000)/1000,r.ready_s||0]));
let svg='';[0,0.5,1].forEach(t=>{const a=x+w*t;svg+=`<line x1="${a}" y1="15" x2="${a}" y2="205" stroke="var(--border)"/><text x="${a}" y="224" text-anchor="middle">${num(max*t,1)}s</text>`});
runs.forEach((r,i)=>{const y=22+i*(170/runs.length),a=(r.scanner_elapsed_ms??r.timed_out_s*1000)/1000,b=r.ready_s;
svg+=`<text x="0" y="${y+17}">${i===0?'Reconcile':'Repeat '+i}</text><rect x="${x}" y="${y}" width="${Math.max(1,w*a/max)}" height="13" rx="3" fill="var(--chart-1)" opacity="${r.completed?1:0.45}"/><text x="${x+w*a/max+7}" y="${y+11}">${r.completed?'':'≥'}${num(a)}s</text>`;
if(b)svg+=`<rect x="${x}" y="${y+18}" width="${Math.max(1,w*b/max)}" height="5" rx="2" fill="var(--chart-2)"/><text x="${x+w*b/max+7}" y="${y+25}">${num(b)}s</text>`;
});$('times').innerHTML=svg;$('times').setAttribute('aria-label',current.host+' '+current.stage+' scan and Ready durations');
$('status').textContent=runs.every(x=>x.completed)?'All shown passes completed. First pass reconciles; later passes may reuse observations.':'Capped passes are incomplete: their full duration is unknown.';
$('pass').replaceChildren(...runs.map((r,i)=>new Option((i===0?'Reconcile':'Repeat '+i)+(r.completed?'':' · cancelled'),i)));$('pass').value=String(runs.length-1);detail();}
function detail(){const i=Number($('pass').value),p=current.profiles[i],idx=current.index[i],r=current.runs[i];$('phases').replaceChildren();
if(p){const phases=Object.entries(p.phases).sort((a,b)=>b[1].worker_ms-a[1].worker_ms).slice(0,6),max=Math.max(1,...phases.map(x=>x[1].worker_ms));phases.forEach(([name,value])=>{const row=document.createElement('div');row.className='phase-row';row.innerHTML=`<span>${name.replaceAll('_',' ')}</span><div class="track"><div class="fill" style="width:${value.worker_ms/max*100}%"></div></div><span class="value">${num(value.worker_ms/1000,3)}s</span>`;$('phases').append(row);});}
const c=p?.entries||{};let text=`${Number(r.items??r.sized??0).toLocaleString()} items · ${Number(r.warnings||0).toLocaleString()} warnings`;
if(idx)text+=` · ${idx.mode}${idx.partial?' · partial watch coverage':''}${idx.lost_events?' · watcher loss forced reconciliation':''}`;
text+=`<br>${Number(c.reused_branches||0).toLocaleString()} branches reused · ${Number(c.reused_sizes||0).toLocaleString()} sizes reused · ${Number(c.size||0).toLocaleString()} size entries visited`;$('counters').innerHTML=text;}
$('host').onchange=choices;$('scope').onchange=choices;$('stage').onchange=draw;$('pass').onchange=detail;choices();
</script></body></html>'''.replace('__DATA__', json.dumps(chart_data))
(base / 'comparison.html').write_text(html)
