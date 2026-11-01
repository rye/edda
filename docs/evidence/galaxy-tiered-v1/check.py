import json,math,collections,bisect
from pathlib import Path
root=Path('/tmp/edda-orion-region')
d=json.loads((root/'RegionMapData.json').read_text())
scale=4096/83
x0,z0=-49985,-24105
rows=[]; spans=[]
for iz,row in enumerate(d['regionmap']):
 end=0; ends=[]; labels=[]
 for length,region in row:
  start=end;end+=length;ends.append(end);labels.append(region)
  if region==18:spans.append((iz,start,end))
 assert end==2048
 rows.append((ends,labels))
def region(x,z):
 if not math.isfinite(x) or not math.isfinite(z):return None
 ix=math.floor((x-x0)/scale);iz=math.floor((z-z0)/scale)
 if not (0<=ix<2048 and 0<=iz<2048):return None
 ends,labels=rows[iz]
 return labels[bisect.bisect_right(ends,ix)] or None
bounds={'x_min':x0+min(a for _,a,_ in spans)*scale,'x_max_exclusive':x0+max(b for _,_,b in spans)*scale,'z_min':z0+min(i for i,_,_ in spans)*scale,'z_max_exclusive':z0+(max(i for i,_,_ in spans)+1)*scale}
checks={'Sol':(0,0,18),'Sagittarius A* vicinity':(0,25900,1),'HIP 76875':(103.59375,265.15625,18),'outside map':(-100000,0,None)}
for label,(x,z,want) in checks.items():assert region(x,z)==want,(label,region(x,z),want)
# Exhaustively check every run endpoint and adjacent grid cell in region 18.
for iz,start,end in spans:
 z=z0+(iz+.5)*scale
 assert region(x0+(start+.5)*scale,z)==18
 assert region(x0+(end-.5)*scale,z)==18
 if start:assert region(x0+(start-.5)*scale,z)!=18
 if end<2048:assert region(x0+(end+.5)*scale,z)!=18
samples={}
for filename in ['spansh-current-prefix-sample.jsonl','spansh-sizing-spread-sample.jsonl','spansh-regional-prefix-sample.jsonl']:
 n=0;selected=0;raw_bytes=0;bodies=0;stations=0; examples=[]
 with Path('.edda/sources',filename).open('rb') as f:
  for line in f:
   v=json.loads(line);n+=1;c=v['coords']
   if region(c['x'],c['z'])!=18:continue
   selected+=1;raw_bytes+=len(line);bs=v.get('bodies') or [];bodies+=len(bs);stations+=len(v.get('stations') or [])+sum(len(b.get('stations') or []) for b in bs)
   if len(examples)<3:examples.append(v['name'])
 samples[filename]={'scanned':n,'selected':selected,'selected_jsonl_bytes':raw_bytes,'bodies':bodies,'station_entries':stations,'examples':examples}
out={'source_commit':'6c1191a58e1e593966f44f16235ab39d1ad24d84','region_id':18,'name':d['regions'][18],'cell_width_ly':scale,'cells':sum(b-a for _,a,b in spans),'bounds_ly':bounds,'known_coordinate_checks':len(checks),'region_row_boundary_checks':len(spans),'samples':samples}
(root/'result.json').write_text(json.dumps(out,indent=2)+'\n')
(root/'region18-spans.json').write_text(json.dumps(spans))
print(json.dumps(out,indent=2))
