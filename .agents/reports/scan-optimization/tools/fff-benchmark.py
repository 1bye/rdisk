import fff,json,time,tempfile,os,shutil
from pathlib import Path
root=Path(__file__).resolve().parents[4]/'target/scan-fixture'
out=Path(__file__).resolve().parents[1]/'fff-evaluation';out.mkdir(exist_ok=True)
rows=[]
# First evaluate the documented default on the unchanged rdisk fixture.
for mode in ('gitignored-default','copied-fixture-with-ignore-whitelist'):
 with tempfile.TemporaryDirectory(prefix='rdisk-fff-fixture-') as isolated:
  fixture=root
  if mode=='copied-fixture-with-ignore-whitelist':
   fixture=Path(isolated)/'home'
   shutil.copytree(root,fixture,ignore=shutil.ignore_patterns('.git','.gitignore'))
   (fixture/'.ignore').write_text('!**/*\n')
  expected=sum(1 for p in fixture.rglob('*') if p.is_file() and '.git' not in p.relative_to(fixture).parts)
  for run in range(3):
   with tempfile.TemporaryDirectory(prefix='rdisk-fff-db-') as state:
    start=time.perf_counter()
    finder=fff.FileFinder(str(fixture),frecency_db_path=state+'/frecency',history_db_path=state+'/history',enable_mmap_cache=False,enable_content_indexing=False,watch=False,follow_symlinks=False)
    complete=finder.wait_for_scan_blocking(30000);elapsed=time.perf_counter()-start
    result=finder.glob('**/*',page_size=100000)
    query=time.perf_counter();finder.glob('**/target/**',page_size=100000);query=time.perf_counter()-query
    rows.append({'mode':mode,'run':run+1,'cold_index_s':elapsed,'warm_glob_s':query,'files':result.total_files,'expected_files':expected,'output_files':sum(any(p in i.relative_path.split('/') for p in ('target','node_modules','.next')) for i in result.items),'complete':complete})
    finder.close()
(out/'results.json').write_text(json.dumps({'version':fff.__version__,'rows':rows,'scope':'Generated fixture only; native Python SDK; content/mmap/watch off; no allocated-block accounting'},indent=2))
print(json.dumps(rows,indent=2))
