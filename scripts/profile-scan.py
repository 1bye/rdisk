#!/usr/bin/env python3
"""Profile a headless scan and optionally its dry-run plan. Never executes a clean.

Usage: profile-scan.py --label STAGE --home HOME --output DIR -- AGENT --serve --profile
Use --root to override the normal system-volume scope (for generated fixtures).
"""
import argparse,collections,json,os,selectors,signal,subprocess,tempfile,time
from pathlib import Path

parser=argparse.ArgumentParser()
parser.add_argument('--label',required=True)
parser.add_argument('--home',required=True)
parser.add_argument('--output',required=True)
parser.add_argument('--runs',type=int,default=2)
parser.add_argument('--root')
parser.add_argument('--timeout',type=float,default=300)
parser.add_argument('--mode',choices=('deep','quick'),default='deep')
parser.add_argument('--plan',action='store_true')
parser.add_argument('cmd',nargs=argparse.REMAINDER)
args=parser.parse_args()
command=args.cmd[1:] if args.cmd[:1]==['--'] else args.cmd
out=Path(args.output);out.mkdir(parents=True,exist_ok=True)
error=open(out/'agent-stderr.txt','wb')
p=subprocess.Popen(command,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=error,bufsize=0,start_new_session=True)
selector=selectors.DefaultSelector();selector.register(p.stdout,selectors.EVENT_READ)
buffer=b''
def send(value):
 p.stdin.write((json.dumps(value)+'\n').encode());p.stdin.flush()
def receive(deadline):
 global buffer
 while b'\n' not in buffer:
  if time.perf_counter()>=deadline: raise TimeoutError('Agent response deadline')
  ready=selector.select(min(1,max(0,deadline-time.perf_counter())))
  if ready:
   chunk=os.read(p.stdout.fileno(),65536)
   if not chunk: raise RuntimeError('Agent exited before Ready')
   buffer+=chunk
 line,buffer=buffer.split(b'\n',1)
 return json.loads(line)
def operation(value,timeout=30):
 send(value);responses=[];deadline=time.perf_counter()+timeout
 while True:
  result=receive(deadline)
  if result['response']=='error':raise RuntimeError(result['data'])
  if result['response']=='ready':return responses
  responses.append(result)
summary={'label':args.label,'home':args.home,'started_utc':time.strftime('%Y-%m-%dT%H:%M:%SZ',time.gmtime()),'runs':[]}
try:
 start=time.perf_counter();hello=operation({'command':'hello'})
 assert hello[0]['response']=='hello' and hello[0]['data']['protocol'] in (1,2,3,4)
 summary['agent']=hello[0]['data'];summary['handshake_s']=time.perf_counter()-start
 volumes=operation({'command':'volumes'})[0]['data']
 home=Path(args.home)
 candidates=[v for v in volumes if home.is_relative_to(Path(v['mount']))]
 volume=max(candidates,key=lambda v:len(Path(v['mount']).parts)) if candidates else {'mount':args.home,'name':'Home'}
 summary['root']=args.root or volume['mount'];summary['volume']=volume
 print(json.dumps({'label':args.label,'root':summary['root'],'handshake_s':summary['handshake_s']}),flush=True)
 for index in range(args.runs):
  start=time.perf_counter();deadline=start+args.timeout
  run={'run':index+1,'first_cached_s':None,'first_found_s':None,'first_sized_s':None,'started_s':None,'finished_s':None,'ready_s':None,'found':0,'sized':0,'warnings':0,'cached_items':0,'timeline':[],'buckets':{},'completed':False,'max_frame_gap_s':0,'max_scan_event_gap_s':0}
  send({'command':'quick_scan' if args.mode=='quick' else 'scan','args':{'root':summary['root'],'stale_days':30}})
  results=None;finished=None;previous_frame=start;previous_scan=start;last_progress=start
  while True:
   try:response=receive(deadline)
   except TimeoutError:
    run['timed_out_s']=time.perf_counter()-start
    send({'command':'cancel'})
    # Give the scanner a short opportunity to stop before terminating its process.
    try:
     while receive(time.perf_counter()+10)['response']!='ready': pass
    except Exception:pass
    break
   now=time.perf_counter();elapsed=now-start
   run['max_frame_gap_s']=max(run['max_frame_gap_s'],now-previous_frame);previous_frame=now
   kind=response['response'];data=response.get('data')
   if kind=='error':run['error']=data;break
   if kind=='scan':
    run['max_scan_event_gap_s']=max(run['max_scan_event_gap_s'],now-previous_scan);previous_scan=now
    event=data['event'];payload=data.get('data')
    bucket=str(int(elapsed//5)*5)
    counts=run['buckets'].setdefault(bucket,{'found':0,'sized':0,'warnings':0})
    if event in ('found','sized'):
     run[event]+=1;counts[event]+=1
     field='first_'+event+'_s'
     if run[field] is None:
      run[field]=elapsed
      print(json.dumps({'label':args.label,'run':index+1,event+'_s':round(elapsed,4)}),flush=True)
    elif event=='warning':
     run['warnings']+=1;counts['warnings']+=1
     samples=run.setdefault('warning_samples',[])
     if len(samples)<12:samples.append(payload)
    elif event=='cached':run['first_cached_s']=elapsed;run['cached_items']=len(payload)
    elif event=='started':run['started_s']=elapsed
    elif event=='finished':run['finished_s']=elapsed;finished=payload;run['scanner_elapsed_ms']=payload['elapsed_ms']
    elif event=='cancelled':run['cancelled']=True
    if len(run['timeline'])<16 and event!='warning':run['timeline'].append({'s':round(elapsed,4),'event':event})
   elif kind=='results':
    results=data;totals=collections.Counter();counts=collections.Counter()
    for item in data:totals[item['category']]+=item['bytes'];counts[item['category']]+=1
    import hashlib
    run['result_digest']=hashlib.sha256(json.dumps(sorted(data,key=lambda i:i['id']),sort_keys=True).encode()).hexdigest()
    run['items']=len(data);run['bytes']=sum(totals.values());run['category_bytes']=dict(totals);run['category_items']=dict(counts)
   elif kind=='ready':
    run['ready_s']=elapsed;run['completed']=finished is not None
    if run['completed']:
     assert finished['items']==len(results)
     assert run['first_found_s']<=run['first_sized_s']<=run['finished_s'] if run['sized'] else True
    break
   if now-last_progress>=10:
    (out/'progress.json').write_text(json.dumps({'elapsed_s':elapsed,**run},indent=2));last_progress=now
  if run['completed'] and args.plan:
   try:
    plan=next(r['data'] for r in operation({'command':'plan'}) if r['response']=='plan')
   except (RuntimeError,TimeoutError,StopIteration) as plan_failure:
    run['plan_error']=str(plan_failure) or 'Plan was not returned'
   else:
    run['first_plan_s']=time.perf_counter()-start
    run['plan_items']=len(plan['items'])
    run['plan_bytes']=plan['bytes']
  summary['runs'].append(run)
  (out/'results.json').write_text(json.dumps(summary,indent=2))
  print(json.dumps({'label':args.label,**{k:v for k,v in run.items() if k not in ['timeline','buckets','category_bytes','category_items']}}),flush=True)
  if not run['completed']:break
finally:
 try:p.stdin.close()
 except Exception:pass
 try:p.wait(timeout=10)
 except subprocess.TimeoutExpired:
  os.killpg(p.pid,signal.SIGTERM)
  try:p.wait(timeout=3)
  except subprocess.TimeoutExpired:os.killpg(p.pid,signal.SIGKILL);p.wait()
 error.close();selector.close()
 summary['process_exit']=p.returncode
 summary['profiles']=[json.loads(line.removeprefix('RDISK_PROFILE ')) for line in (out/'agent-stderr.txt').read_text().splitlines() if line.startswith('RDISK_PROFILE ')]
 summary['index']=[json.loads(line.removeprefix('RDISK_INDEX ')) for line in (out/'agent-stderr.txt').read_text().splitlines() if line.startswith('RDISK_INDEX ')]
 (out/'results.json').write_text(json.dumps(summary,indent=2))
