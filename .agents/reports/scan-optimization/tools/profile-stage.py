import argparse,hashlib,json,os,re,shutil,subprocess,tempfile,time
from pathlib import Path
p=argparse.ArgumentParser();p.add_argument('stage');p.add_argument('--host',choices=['local','devbox'],default='local');p.add_argument('--threads',type=int,default=8);p.add_argument('--runs',type=int,default=1);p.add_argument('--timeout',type=int,default=180);p.add_argument('--fixture',action='store_true');p.add_argument('--ssh-hostname');a=p.parse_args()
assert re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._-]*',a.stage), 'Use a simple stage name'
repo=Path(__file__).resolve().parents[4];target='aarch64-apple-darwin' if a.host=='local' else 'x86_64-unknown-linux-musl'
archive=repo/'target/scan-profiles'/a.stage/target;archive.mkdir(parents=True,exist_ok=True)
binary=archive/'rdisk-agent'
if not binary.exists():shutil.copy2(repo/'assets/agents'/target/'rdisk-agent',binary)
mode='fixture' if a.fixture else 'system';label=f'{a.stage}-{a.host}-{mode}-t{a.threads}'
out=repo/'.agents/reports/scan-optimization'/label;out.mkdir(parents=True,exist_ok=True)
source=hashlib.sha256()
for f in sorted((repo/'crates/rdisk-scan/src').glob('*.rs')):source.update(f.read_bytes())
(out/'build.json').write_text(json.dumps({'stage':a.stage,'host':a.host,'threads':a.threads,'mode':mode,'binary_sha256':hashlib.sha256(binary.read_bytes()).hexdigest(),'workspace_scanner_source_sha256_at_run':source.hexdigest()},indent=2))
ssh=['ssh','-T','-o','BatchMode=yes','-o','ConnectTimeout=10','-o','ServerAliveInterval=10','-o','ServerAliveCountMax=2','--','devbox']
if a.ssh_hostname:ssh[2:2]=['-o','Hostname='+a.ssh_hostname]
if a.host=='local':
 state=Path(tempfile.mkdtemp(prefix='rdisk-profile-'));(state/'state').mkdir()
 home=str(repo/'target/scan-fixture') if a.fixture else str(Path.home())
 cmd=[str(binary),'--serve','--profile','--scan-threads',str(a.threads),'--state',str(state/'state'),'--trash',str(state/'trash')]
 if a.fixture:cmd+=['--home',home]
else:
 with binary.open('rb') as b:
  response=subprocess.run(ssh+['umask 077; d=$(mktemp -d /tmp/rdisk-profile.XXXXXXXX) || exit; cat > "$d/rdisk-agent" && chmod 700 "$d/rdisk-agent" && printf "%s\\n" "$d"'],stdin=b,capture_output=True,check=True,timeout=60)
 remote=response.stdout.decode().strip();assert re.fullmatch(r'/tmp/rdisk-profile\.[A-Za-z0-9]{8}',remote)
 home='/tmp/rdisk-scan-fixture' if a.fixture else '/home/bye'
 command=f'd={remote}; trap \'rm -rf -- "$d"\' EXIT; mkdir -p "$d/state"; "$d/rdisk-agent" --serve --profile --scan-threads {a.threads} --state "$d/state" --trash "$d/trash"'
 if a.fixture:command+=' --home '+home
 cmd=ssh+[command]
args=['python3','-u',str(repo/'scripts/profile-scan.py'),'--label',label,'--home',home,'--output',str(out),'--runs',str(a.runs),'--timeout',str(a.timeout)]
if a.fixture:args+=['--root',home]
try:subprocess.run(args+['--']+cmd,check=True)
finally:
 if a.host=='local':shutil.rmtree(state)
