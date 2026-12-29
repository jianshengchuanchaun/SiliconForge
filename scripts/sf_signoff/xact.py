"""Operator-authorized local Calibre xACT adapter, with no network client.

Run on the licensed EDA host. The operator pins the *trusted* run plan and its
installation assets. TVF decks execute code, so a digest is not a sandbox.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time

if __package__:
    from . import memory, pex, reports
else:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import memory, pex, reports


def run(db, plan, out, pin, authorized):
    pex.check(authorized is True and isinstance(pin,str) and re.fullmatch('[0-9a-f]{64}',pin)
              and pex.digest(plan)==pin,
              'Explicit authorization and the trusted plan digest are required')
    data=pex.obj(plan)
    pex.check(data['schema']=='siliconforge.xact-plan.v1' and data['release_allowed'] is False,
              'Unexpected extraction plan')
    binding=pex.verified(db)
    pex.check(data['binding']==binding and data['binding']['stack_confirmed'] is binding['stack_confirmed']
              and pex.digest(plan)==pin,'Plan belongs to a different design')
    pex.check(not pex.is_within(out.resolve(),db.resolve()),'Use a new separate output directory')
    root=plan.resolve().parent
    exe=Path(data['calibre'])
    pex.check(exe.is_absolute() and exe.is_file() and pex.digest(exe)==data['calibre_sha256'],
              'Unpinned tool installation')
    template=pex.safe(root,data['deck'],data['deck_sha256'])
    meta,inputs=pex.extraction_inputs(root,data,db/'r6'/'source.cdl',plan=True)
    tech=data['assets']
    pex.check(isinstance(tech,dict) and 0<len(tech)<=512,'No process files selected')
    def verify_assets():
        pex.check(pex.digest(plan)==pin and pex.digest(exe)==data['calibre_sha256']
                  and pex.digest(template)==data['deck_sha256'], 'Extraction plan or installation changed')
        for src,expected in inputs.values():
            pex.safe(root,src.name,expected)
        for path,expected in tech.items():
            pex.check(Path(path).is_absolute() and pex.digest(Path(path))==expected,'Extraction technology changed')
    verify_assets()
    env=os.environ.copy()
    for name,value in data['environment'].items():
        pex.check(re.fullmatch('[A-Z][A-Z0-9_]{0,80}',name) and isinstance(value,str) and
                  name not in {'PATH','HOME','SHELL','IFS','PYTHONPATH'} and
                  not name.startswith(('LD_','DYLD_','BASH_','PYTHON')), 'Unexpected process setting')
        env[name]=value
    cpus=data['cpus']
    pex.check(type(cpus) is int and 1<=cpus<=64 and data['format'] in ('DSPF','SPEF','SPICE'),
              'Unsupported compute budget or file format')
    audit=data.get('audit_signed_resistors',False)
    mirrors=data.get('audit_mirrored_coupling',False)
    pex.check(type(audit) is bool and (not audit or data['format'] in ('DSPF','SPEF')),
              'Use a boolean signed-resistor audit option for DSPF or SPEF only')
    pex.check(type(mirrors) is bool and (not mirrors or data['format']=='SPEF'),
              'Use a boolean mirrored-coupling audit option for SPEF only')
    pex.check(isinstance(data['corner'],str) and re.fullmatch(r'[A-Za-z0-9 ._+-]{1,100}',data['corner']),
              'Invalid extraction corner')
    net=data['netlist']
    pex.check(re.fullmatch('[A-Za-z0-9_][A-Za-z0-9_.-]{0,157}',net)
              and net.lower().endswith(('.spf','.dspf','.spef','.sp')), 'Invalid output filename')
    limits=memory.budget(data['resource_budget']) if 'resource_budget' in data else None
    out.mkdir(mode=0o700,parents=True)
    out=out.resolve(strict=True)
    work=out/'run'
    if limits is not None:
        staged = [db/'r6'/'input.gds',db/'r6'/'source.cdl',template,*(src for src,_ in inputs.values())]
        initial=memory.preflight(out,limits,sum(src.stat().st_size for src in staged))
        memory.save(out/'capacity.json',initial)
        pex.check(initial['status']=='PRECHECK_OK','Capacity preflight: '+initial['status'])
        # Keep temporary work on the checked filesystem for this session.
        env['TMPDIR']=str(work.resolve())
    work.mkdir(mode=0o700)
    for fn,field in [('input.gds','checked_sha256'),('source.cdl','source_sha256')]:
        shutil.copyfile(db/'r6'/fn,work/fn)
        pex.check(pex.digest(work/fn)==binding[field],'Input digest changed')
    for name,(src,expected) in inputs.items():
        shutil.copyfile(src,work/name)
        pex.safe(work,name,expected)
    deck=work/'extract.tvf'
    shutil.copyfile(template,deck)
    pex.check(pex.digest(deck)==data['deck_sha256'],'Rule deck changed')
    receipt=dict(**meta,schema='siliconforge.pex-run.v1',engine='Calibre xACT',binding=binding,
                 format=data['format'],corner=data['corner'],deck_sha256=data['deck_sha256'],
                 technology_sha256=hashlib.sha256(json.dumps(tech,sort_keys=True).encode()).hexdigest(),
                 device_layout_effects=data.get('device_layout_effects','UNCONFIRMED'),
                 plan_sha256=pin,calibre_sha256=data['calibre_sha256'],release_allowed=False,steps=[])
    if audit:
        receipt['audit_signed_resistors']=True
    if mirrors:
        receipt['audit_mirrored_coupling']=True
    if limits is not None:
        receipt['capacity_sha256']=pex.digest(out/'capacity.json')
    def verify_staged():
        verify_assets()
        pex.safe(work,'extract.tvf',data['deck_sha256'])
        pex.safe(work,'input.gds',binding['checked_sha256'])
        pex.safe(work,'source.cdl',binding['source_sha256'])
        for name,(_,expected) in inputs.items():
            pex.safe(work,name,expected)
        for job in receipt['steps']:
            pex.safe(work,job['stage']+'.log',job['log_sha256'])
            if limits is not None:
                pex.safe(out,job['stage']+'.resources.json',job['resource_sha256'])
        if limits is not None:
            pex.safe(out,'capacity.json',receipt['capacity_sha256'])
    def invoke(stage,args):
        verify_staged()
        job=dict(stage=stage,args=args,started=int(time.time()))
        log=work/(stage+'.log')
        argv=[str(exe),*args,deck.name]
        with log.open('xb') as f:
            if limits is None:
                result=subprocess.run(argv,cwd=work,env=env,stdin=subprocess.DEVNULL,
                                      stdout=f,stderr=subprocess.STDOUT,timeout=86400)
                rc=result.returncode
            else:
                path=out/(stage+'.resources.json')
                monitor=memory.supervise(stage,argv,work,env,f,limits,path)
                rc=monitor['exit_code']
                pex.check(pex.obj(path)==monitor,'Changed resource diagnostic')
                job.update(status=monitor['status'],resource_sha256=pex.digest(path))
        job.update(exit_code=rc,finished=int(time.time()),log_sha256=pex.digest(log))
        receipt['steps'].append(job)
        (work/'execution.json').write_text(json.dumps(receipt,indent=2),encoding='utf8')
        pex.check(job.get('status','SUCCESS')=='SUCCESS',stage+' resources: '+job.get('status','unknown'))
        pex.check(type(rc) is int and rc==0,'Nonzero return code from '+stage)
        verify_staged()
    spef_top=binding['top'] if data['format']=='SPEF' else None
    lvs_args,xact_args=pex.xact_commands(meta['extraction_level'],cpus,spef_top=spef_top)
    invoke('lvs',lvs_args)
    report=work/'lvs.report'
    pex.check(report.is_file() and not report.is_symlink(),'Missing extraction LVS report')
    raw=report.read_bytes()
    receipt['lvs_report_sha256']=hashlib.sha256(raw).hexdigest()
    check=reports.parse_lvs(raw.decode('latin1'))
    pex.check(check['status']=='PASS' and check['count']==0
              and check['evidence']['layout_primary']==check['evidence']['source_primary']==binding['top'],
              'Extraction LVS did not match')
    pex.check(not (work/net).exists(),'Stale parasitic output')
    if spef_top is not None:
        spice=work/lvs_args[-1]
        pex.check(spice.is_file() and not spice.is_symlink() and spice.stat().st_size>0
                  and pex.is_within(spice.resolve(),work), 'Missing SPEF layout reference')
        receipt['layout_spice_sha256']=pex.digest(spice)
    invoke('xact',xact_args)
    if spef_top is not None:
        pex.check(pex.digest(spice)==receipt['layout_spice_sha256'],'Layout reference changed')
        pex.xact_summary(work/'xact.log', require_errors=True)
    pex.safe(work,'lvs.report',receipt['lvs_report_sha256'])
    pex.check(pex.verified(db)==binding,'Verified extraction inputs changed')
    receipt.update(exit_code=0,lvs='CORRECT',netlist=net,netlist_sha256=pex.digest(work/net),
                   log='xact.log',log_sha256=pex.digest(work/'xact.log'))
    path=work/'receipt.json'
    with path.open('x',encoding='utf8') as fp:
        json.dump(receipt,fp,indent=2)
    return pex.run(db,path,out/'pex')


if __name__=='__main__':
    cli=argparse.ArgumentParser(description=__doc__)
    for key in ('db','plan','out'):
        cli.add_argument(key,type=Path)
    cli.add_argument('sha256')
    cli.add_argument('--authorize-extract',action='store_true')
    args=cli.parse_args()
    try:
        print(json.dumps(run(args.db,args.plan,args.out,args.sha256,args.authorize_extract)))
    except (ValueError,TypeError,KeyError,OSError,subprocess.SubprocessError) as e:
        print('No extracted verdict: '+str(e)[:220],file=sys.stderr)
        sys.exit(2)
