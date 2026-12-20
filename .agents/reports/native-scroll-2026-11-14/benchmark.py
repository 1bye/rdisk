import argparse,json,math,socket,time,statistics
from pathlib import Path
p=argparse.ArgumentParser();p.add_argument('--control',required=True);p.add_argument('--out',required=True);p.add_argument('--seconds',type=float,default=4);p.add_argument('--hz',type=float,default=60);p.add_argument('--cold',action='store_true');args=p.parse_args()
manifest=next(Path(args.control).glob('*.json'));instance=json.loads(manifest.read_text());runtime=instance['info']['runtime_id'];endpoint=manifest.with_suffix('.sock')
assert instance['info']['element_inspection']=='captured', 'Benchmark requires enabled native inspection'
def ctl(kind,action,**values):
    req={'protocol':1,'runtime_id':runtime,'key':None,'message':{'type':kind,'value':{'type':action,**values}}}
    with socket.socket(socket.AF_UNIX,socket.SOCK_STREAM) as sock:
        sock.settimeout(10);sock.connect(str(endpoint));sock.sendall(json.dumps(req).encode()+b'\n');result=b''
        while not result.endswith(b'\n'):
            chunk=sock.recv(65536)
            if not chunk:raise RuntimeError('control disconnected')
            result+=chunk
    result=json.loads(result)
    if 'Err' in result:raise RuntimeError(result['Err'])
    return result['Ok']
def query(action,**values):return ctl('query',action,**values)
def command(action,**values):return ctl('command',action,**values)
w=query('preview')['value'][0];f=w['frame'];c=w['content']
point={'window':w['window'],'native_id':w['native_id'],'generation':w['generation'],'geometry':[round(v*64) for v in [f['width'],f['height'],c['x'],c['y'],c['width'],c['height']]],'x':int(c['width']*.7),'y':int(c['height']*.75)}
def wheel(index):
    dy=16 if args.cold or index%120<60 else -16
    command('preview_input',point=point,input={'type':'scroll','dx':0,'dy':dy})
captured=[]
cursor=0
collecting=False
last_capture=None
def collect():
    global cursor,last_capture
    last_capture=query('frames',after=cursor)['value']
    captured.extend(last_capture['frames'])
    if last_capture['frames']:cursor=last_capture['frames'][-1]['sequence']
def gesture(seconds):
    start=time.monotonic();index=0;latencies=[]
    while time.monotonic()-start<seconds:
        before=time.monotonic();wheel(index);latencies.append((time.monotonic()-before)*1000);index+=1
        if collecting and index%8==0:collect()
        delay=start+index/args.hz-time.monotonic()
        if delay>0:time.sleep(delay)
    return index,latencies
# Warm the visible text, native icons and the same scroll range before timing.
if not args.cold:
    for index in range(120):
        wheel(index)
        time.sleep(.005)
command('record_frames',enabled=True,lease_ms=5000)
collecting=True
try:inputs,latencies=gesture(args.seconds)
finally:command('record_frames',enabled=False,lease_ms=0)
collect();frames=last_capture;frames['frames']=captured;Path(args.out+'.frames.json').write_text(json.dumps(frames))
assert captured, 'No native draw frames were recorded'
sequences=[frame['sequence'] for frame in captured]
assert len(sequences)==len(set(sequences)) and all(b==a+1 for a,b in zip(sequences,sequences[1:])), 'Frame export has gaps or duplicates'
def stats(values):
    values=sorted(values)
    return {'n':len(values),'median_ms':statistics.median(values),'p95_ms':values[math.ceil(.95*len(values))-1],'max_ms':max(values),'over_16_ms':sum(v>=16 for v in values)} if values else {}
draw=[f['draw_us']/1000 for f in frames['frames']];dirty=[f['dirty_to_draw_us']/1000 for f in frames['frames'] if f.get('dirty_to_draw_us') is not None]
summary={'pid':instance['pid'],'inputs':inputs,'seconds':args.seconds,'requested_input_hz':args.hz,'cold':args.cold,'draw':stats(draw),'dirty_to_draw':stats(dirty),'input_ack':stats(latencies),'recording':frames['recording']};Path(args.out+'.summary.json').write_text(json.dumps(summary,indent=2));print(json.dumps(summary))
