import os,subprocess,sys,time
from pathlib import Path
root=Path(sys.argv[1]);
if root.exists() and any(root.iterdir()):raise SystemExit("Choose a new empty fixture directory")
root.mkdir(parents=True,exist_ok=True)
stamp=int(time.time())-60*86400
payload=b'x'*4096
for index in range(100):
 project=root/'projects'/f'p{index:03}';(project/'src').mkdir(parents=True,exist_ok=True)
 manifest=project/('Cargo.toml' if index%2==0 else 'package.json')
 manifest.write_text('[package]\nname="fixture"\nversion="0.1.0"\n' if index%2==0 else '{}')
 for n in range(30):(project/'src'/f's{n:03}.txt').write_bytes(payload)
 for f in [manifest,*list((project/'src').iterdir())]:os.utime(f,(stamp,stamp))
 if index%4==0:os.utime(project/'src'/'s000.txt',None)
 outputs=['target'] if index%2==0 else ['node_modules','.next']
 for name in outputs:
  output=project/name;output.mkdir(exist_ok=True)
  for n in range(120):
   d=output/f'd{n//20:02}';d.mkdir(exist_ok=True);(d/f'f{n:03}').write_bytes(payload)
  os.link(output/'d00/f000',output/'inside-link')
 for n in range(2):
  p=root/'Downloads'/f'old{index:03}'/f'f{n}';p.parent.mkdir(parents=True,exist_ok=True);p.write_bytes(payload);os.utime(p,(stamp,stamp))
 os.utime(root/'Downloads'/f'old{index:03}',(stamp,stamp))
(root/'.gitignore').write_text('target/\nnode_modules/\n.next/\n')
env=os.environ.copy();env.update(GIT_CONFIG_GLOBAL='/dev/null',GIT_CONFIG_SYSTEM='/dev/null',GIT_AUTHOR_DATE=f'{stamp} +0000',GIT_COMMITTER_DATE=f'{stamp} +0000')
for args in [['init','-b','main'],['add','.'],['-c','user.name=Fixture','-c','user.email=fixture@localhost','-c','core.hooksPath=/dev/null','commit','-m','Fixture']]:
 subprocess.run(['git','-C',str(root)]+args,env=env,check=True,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
print(root)
