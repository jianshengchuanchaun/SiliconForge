"""Propose a bounded access-point change for a fully identified set of via markers.

One approved alternative pin center, one library master and one routing layer.
Keep the library immutable. Any new layout still needs fresh physical checks.
"""
import argparse
import sys
from pathlib import Path
from collections import Counter
if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    __package__ = "sf_signoff"
from .power_eco import check, decode, encode, inputs_for, local, pinned, sha
from .reports import _rdb, parse_drc


def point(p):
    return isinstance(p,list) and len(p)==2 and all(type(n) is int and 0<=n<2**31 for n in p)


def match(build,tech,plan,units,markers):
    """Require a bijection between full-cut markers and placements of this master."""
    master=plan['master']
    pin=tech['masters'][master]['pins'][plan['pin']]
    a,b=plan['before'],plan['after']
    check(point(a) and point(b) and a!=b and pin['pin']==a and pin['level']==1
          and a[0]==b[0] and tech['grid']>0 and not b[1]%tech['grid'], 'Unapproved access move')
    size=tech['cuts'][0]
    check(type(size) is int and size>0 and size%2==0 and size<=2*b[1]<=2*tech['height']-size,
          'Proposed pin extends outside cell height')
    half=size//2
    inst={}
    for item in build['instances']:
        if item['master']!=master:
            continue
        check(item['role']=='active' and item['orient'] in ('N','FS') and item['height']==tech['height']
              and size<=2*b[0]<=2*item['width']-size,'Unsupported master placement')
        x=item['x']+a[0]
        y=item['y']+(a[1] if item['orient']=='N' else item['height']-a[1])
        rect=(x-half,y-half,x+half,y+half)
        check(rect not in inst,'Ambiguous placement')
        inst[rect]=item['name']
    via={}
    for wire in build['wires']:
        key=tuple(wire['rect'])
        if key in inst and wire['kind']=='via' and wire['layer']==tech['vias'][0]:
            check(key not in via,'Ambiguous via')
            via[key]=wire['net']
    check(inst and inst.keys()==via.keys() and len(inst)==plan['expected_sites']<=256,
          'Access point is not uniquely identified on every instance')
    primary=plan['enclosure_rule']
    allowed=plan['rules']
    check(primary in allowed and all(type(v) is int and v==len(inst) for v in allowed.values())
          and Counter(m['rule'] for m in markers)==allowed,'Incomplete or unrelated errors')
    dbu=tech['dbu_per_micron']
    check(build['dbu_per_micron']==dbu and units>0 and dbu>0,'Invalid scale')
    sites=Counter()
    for m in markers:
        box=[z*dbu for z in m['bbox_dbu']]
        check(m['kind']=='polygon' and box[2]>box[0] and box[3]>box[1],'Invalid marker')
        hits=[rect for rect in inst if rect[0]*units<=box[0] and rect[1]*units<=box[1]
              and rect[2]*units>=box[2] and rect[3]*units>=box[3]]
        check(len(hits)==1 and (m['rule']!=primary or box==[n*units for n in hits[0]]),
              'Marker outside targeted via')
        sites[(hits[0],m['rule'])]+=1
    check(all(sites[r,k]==1 for r in inst for k in allowed),'Missing or repeated per-site evidence')
    return [dict(instance=inst[r],net=via[r],box=list(r)) for r in sorted(inst)]


def run(db,policy,out):
    db=db.resolve(strict=True)
    root=policy.resolve(strict=True).parent
    check(not out.exists() and not out.resolve().is_relative_to(db) and
          not any((p/'r0/manifest.json').exists() for p in out.resolve().parents),'Use an independent output directory')
    raw=local(root,policy.name,65536).read_bytes()
    plan=decode(raw)
    check(plan['schema']=='siliconforge.access-eco.v1' and plan['release_allowed'] is False
          and type(plan['expected_sites']) is int and type(plan.get('screen_only',False)) is bool,'Invalid policy')
    m=decode(local(db,'r4/manifest.json',16<<20).read_bytes())
    project,tech,files=inputs_for(db,plan['binding'])
    body=decode(pinned(db,'r4/artifacts/build.json',m['files']['artifacts/build.json'],512<<20))
    check(body['layout_sha256']==plan['binding']['layout_sha256'] and m['data']['summary']['top']==plan['top'],
          'Design mismatch')
    raw_rdb=pinned(root,plan['rdb'],plan['rdb_sha256'],64<<20)
    units,markers=_rdb(raw_rdb.decode('latin1'),plan['top'],plan['rules'])
    if not plan.get('screen_only',False):
        # A production recommendation re-parses the official summary and coordinates.
        # The operator may also screen a preliminary marker export before r6 exists.
        head=plan.get('verify_head')
        check(type(head) is str and len(head)==64,'Missing verified revision')
        final=decode(pinned(db,'r6/manifest.json',head))
        r5=decode(pinned(db,'r5/manifest.json',final['parent']))
        check(r5['parent']==plan['binding']['stream_head'] and final['stage']=='verify' and
              final['data']['layout_sha256']==body['layout_sha256'] and final['data']['release_allowed'] is False,
              'Physical report not bound to selected stream')
        def get(name):
            return pinned(db,'r6/'+name,final['files'][name],64<<20)
        run_data=decode(get('result.json'))
        check(run_data['outcome']=='CHECKED' and run_data['release_allowed'] is False and
              run_data['checked']['layout_sha256']==final['data']['checked_sha256'] and
              run_data['checked']['lvs']['status']==run_data['checked']['erc']['status']=='PASS',
              'Require a checked layout with matched LVS and clean ERC')
        drc=parse_drc(get('checked/drc.summary').decode('latin1'),get('checked/drc.results').decode('latin1'))
        check(drc['status']=='FAIL' and drc['count']==len(markers) and drc['violations']==markers
              and drc['evidence']['rdb_units_per_um']==units and drc['evidence']['primary']==plan['top']
              and run_data['checked']['drc']['count']==len(markers),'Observed and verified violations differ')
    targets=match(body,tech,plan,units,markers)
    tech['masters'][plan['master']]['pins'][plan['pin']]['pin']=plan['after']
    name=project['tech']
    files[name]=encode(tech)
    project['sha256'][name]=sha(files[name])
    files['project.json']=encode(project)
    result=dict(schema='siliconforge.access_eco.v1',status='CANDIDATE',policy_sha256=sha(raw),
                binding=plan['binding'],project_sha256=plan['binding']['project_sha256'],
                candidate_sha256=sha(files['project.json']),candidate_project='project/project.json',
                rdb_sha256=sha(raw_rdb),targets=targets,master=plan['master'],pin=plan['pin'],
                before=plan['before'],after=plan['after'],candidate_verified=False,
                scope=('operator_selected_markers_only' if plan.get('screen_only') else 'verified_markers'),
                release_allowed=False,human_approval='PENDING')
    out.mkdir(mode=0o700,parents=True)
    for key,data in files.items():
        path=out/'project'/key
        path.parent.mkdir(parents=True,exist_ok=True)
        with path.open('xb') as f:
            f.write(data)
    with (out/'manifest.json').open('xb') as f:
        f.write(encode(result))
    return result


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    for key in ('db','policy','out'):
        parser.add_argument(key,type=Path)
    args=parser.parse_args()
    try:
        sys.stdout.buffer.write(encode(run(args.db,args.policy,args.out)))
    except (OSError,ValueError,KeyError,TypeError,IndexError,OverflowError) as e:
        sys.exit('Cannot recommend access correction: '+str(e)[:180])