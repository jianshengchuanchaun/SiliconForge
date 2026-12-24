"""Offline end-to-end checks for the bundled Rust implementation flow."""
from hashlib import sha256
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BINARY = 'siliconforge.exe' if sys.platform == 'win32' else 'siliconforge'
EXE = ROOT / BINARY if (ROOT / BINARY).is_file() else ROOT / 'target/debug' / BINARY


def check(*args, success=True):
    cp = subprocess.run([EXE, *args], input=b'', capture_output=True, timeout=90)
    assert (cp.returncode == 0) == success, (args, cp.stderr[:400])
    return json.loads(cp.stdout if success else cp.stderr)


def rpc(proc, name, args=None, rpc_method='tools/call'):
    request = dict(jsonrpc='2.0', id=11, method=rpc_method,
                   params=dict(name=name, arguments={} if args is None else args))
    proc.stdin.write(json.dumps(request).encode()+b'\n')
    proc.stdin.flush()
    return json.loads(proc.stdout.readline())


def test_agent(project, out, build, change=None):
    proc = subprocess.Popen([EXE,'mcp','--project',project,out],
                            stdin=subprocess.PIPE,stdout=subprocess.PIPE)
    try:
        assert 'result' in rpc(proc,'',rpc_method='initialize')
        def names():
            return {t['name'] for t in rpc(proc,'',rpc_method='tools/list')['result']['tools']}
        def data(name):
            reply=rpc(proc,name)['result']
            assert not reply['isError'], reply
            return json.loads(reply['content'][0]['text'])
        assert names()=={'run_backend','build_status'}
        assert data('build_status')['stage']=='ready'
        assert rpc(proc,'run_backend',dict(command='denied'))['result']['isError']
        assert 'error' in rpc(proc,'run_drc')
        assert not out.exists()
        if change is not None:
            change.write_bytes(change.read_bytes()+b'\n')
            assert rpc(proc,'run_backend')['result']['isError'] and not out.exists()
            return
        result = data('run_backend')
        assert json.loads(proc.stdout.readline())['method']=='notifications/tools/list_changed'
        assert result == build == data('build_status')
        assert data('layout_summary')['cells'] and not data('review_status')['release_allowed']
        assert 'error' in rpc(proc,'run_backend')
        assert not {'save_box','run_drc','run_lvs','run_signoff','repair_and_verify'} & names()
    finally:
        proc.stdin.close()
        assert proc.wait(timeout=30)==0
        proc.stdout.close()


def test(root):
    example = ROOT/'examples/physical'
    src = root/'工程 sample'
    shutil.copytree(example,src)
    project=src/'project.json'
    out=root/'信号布线'
    build=check('implement',project,out)
    assert build==json.loads((out/'build.json').read_bytes())
    assert [build[k] for k in ('stage','instances','signal_nets','terminals','ports','release_allowed')]==[
        'streamed',10,15,38,8,False]
    assert set(build['verification'].values())=={'NOT_RUN'}
    assert build['layout_sha256']==sha256((out/'layout.gds').read_bytes()).hexdigest()
    for name,h in build['auxiliary_sha256'].items():
        assert h==sha256((out/name).read_bytes()).hexdigest()
    check('implement',project,out,success=False)
    check('mcp','--project',project,root/'forbidden','--output',root/'oops',success=False)
    check('mcp','--project',project,root/'forbidden','--pdk-template',project,success=False)
    check('mcp','--project',project,root/'forbidden','--allow-repair',success=False)
    test_agent(project, root/'mcp',build)
    test_agent(project, root/'changed',build,src/'tiny.lef')
    (src/'tiny.lef').write_bytes((example/'tiny.lef').read_bytes())
    plan=json.loads(project.read_bytes())
    for patch in (dict(lef='../bad.lef'),dict(binary='cmd'),dict(utilization=0)):
        project.write_text(json.dumps({**plan,**patch}),encoding='utf8')
        check('implement',project,root/'bad',success=False)
        assert not (root/'bad').exists()
    doc=out/'physical.json'
    original=doc.read_bytes()
    dest=root/'copy.gds'
    def stream(success=False):
        return check('stream-out',out,src/'tiny-cells.gds',src/'route.json',
                     src/'stream.json',dest,success=success)
    def corrupt(edit):
        data=json.loads(original)
        edit(data)
        doc.write_text(json.dumps(data),encoding='utf8')
        stream()
        assert not dest.exists()
    def cut(data):
        net=next(n for n in data['nets'] if any(s['layer'].startswith('V') for s in n['shapes']))
        via=next(s for s in net['shapes'] if s['layer'].startswith('V'))
        net['shapes'].remove(via)
    def add_cut(data):
        for n in data['nets']:
            for s in n['shapes']:
                if s['layer'].startswith('V'):
                    n['shapes'].append(s)
                    return
        raise AssertionError('Expected a cut')
    corrupt(cut)
    corrupt(add_cut)
    corrupt(lambda d:d.update(dbu_per_micron=2000))
    corrupt(lambda d:d['instances'][0].update(x=0))
    corrupt(lambda d:d['nets'][0]['terminals'][0].update(pin='SWAPPED'))
    corrupt(lambda d:d['nets'][0]['shapes'][0].update(layer='BAD'))
    doc.write_bytes(original)
    for file in ('tiny-cells.gds','route.json'):
        path=src/file
        path.write_bytes(path.read_bytes()+b'\n')
        stream()
        path.write_bytes((example/file).read_bytes())
    assert stream(True)['layout_sha256']==build['layout_sha256']
    stream()
    assert dest.read_bytes()==(out/'layout.gds').read_bytes()
    assert not (root/'forbidden').exists()
    print('PASS bundled CLI + MCP, deterministic GDS, 10 cells / 15 nets / 38 terminals, '
          'changed inputs, unexpected options, missing/duplicate cuts, DBU, placement, pins, layers and overwrite guards')


if __name__=='__main__':
    with tempfile.TemporaryDirectory() as tmp:
        test(Path(tmp))
