"""Independent two-state equivalence proof for synchronous SiliconForge netlists."""
import argparse
import os
import hashlib
import json
import re
import shutil
import subprocess
import sys
from pathlib import Path

ID = re.compile(r"[a-zA-Z_][a-zA-Z0-9_$]*\Z")


def require(ok, why):
    if not ok:
        raise ValueError(why)


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def asset(root, rev, m, key):
    base = root / ('r%d' % rev)
    p = (base / key).resolve(strict=True)
    require(p.is_relative_to(base) and p.stat().st_size <= 64 << 20, 'Invalid database asset')
    data = p.read_bytes()
    require(sha(data) == m['files'][key], 'Content changed since sealing')
    return data


def library_models(library):
    """Bind explicitly supported Boolean families and positive-edge flip-flops."""
    models = {}
    for corner in library['corners']:
        current = {}
        for name, cell in corner['cells'].items():
            kind, out = cell['kind'], cell['output']
            pins = sorted(cell['inputs'])
            require(all(ID.fullmatch(x) for x in [name, out, *pins]), 'Bad module or pin')
            if kind == 'DFF':
                clk, data = cell['clock'], cell['data']
                require(sorted([clk, data]) == pins and clk != data, 'Unsupported DFF')
                qn = cell.get('complement')
                require(qn is None or (ID.fullmatch(qn) and qn not in pins + [out]),
                        'Invalid complementary DFF output')
                extra = f', output wire {qn}' if qn else ''
                body = f'output reg {out}{extra}); always @(posedge {clk}) {out} <= {data};'
                if qn:
                    body += f' assign {qn} = ~{out};'
            else:
                require(kind in ('AND2', 'XOR2', 'NAND2', 'INV') and len(pins) == (1 if kind == 'INV' else 2),
                        'Unsupported logic family')
                expr = '~' + pins[0] if kind == 'INV' else (' & ' if kind == 'AND2' else ' ^ ').join(pins)
                if kind == 'NAND2':
                    expr = '~(' + ' & '.join(pins) + ')'
                body = f'output wire {out}); assign {out} = {expr};'
            current[name] = f"module {name}(input wire {', '.join(pins)}, {body} endmodule"
        require(not models or models == current, 'Inconsistent cell models across corners')
        models = current
    require(models, 'Missing models')
    return '\n'.join(models.values()) + '\n'


def standalone_source(raw):
    """Keep the local compiler limited to the sealed scalar/RTL subset."""
    require(raw and not any(char in raw for char in (b'\x00', b'\x60', b'\\', b'"'))
            and not re.search(rb'(?<![A-Za-z0-9_$])\$', raw),
            'Only self-contained RTL without directives, file I/O or system tasks is supported')


def lower(engine, folder, stem, top, parameters=None):
    require(ID.fullmatch(top) and ID.fullmatch(stem), 'Bad module or source identifier')
    standalone_source((folder / (stem + '.v')).read_bytes())
    parameters = parameters or {}
    require(all(ID.fullmatch(k) and type(v) is int and v >= 0 for k,v in parameters.items()),
            'Invalid RTL parameters')
    params = ''.join(f' -chparam {k} {v}' for k,v in parameters.items())
    cmd = (f'read_verilog {stem}.v; hierarchy -check -top {top}{params}; proc; flatten; '
           f'opt_clean; techmap; opt_clean; check -assert; write_json {stem}.json')
    run = subprocess.run([engine, '-p', cmd], cwd=folder, stdout=subprocess.PIPE,
                         stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, timeout=360)
    (folder / (stem + '.log')).write_bytes(run.stdout)
    require(run.returncode == 0, 'Yosys failed on ' + stem + '. See local log')
    return json.loads((folder / (stem + '.json')).read_bytes())['modules'][top]


def ports(module, side):
    answer = {}
    for name, port in module['ports'].items():
        require(port['direction'] in ('input','output') and not port.get('upto') and
                not port.get('offset') and ID.fullmatch(name), 'Unsupported port convention')
        if port['direction'] != side:
            continue
        for i, bit in enumerate(port['bits']):
            key = name if len(port['bits']) == 1 else name + str(i)
            require(key not in answer, 'Ambiguous flattened port')
            answer[key] = bit
    return answer


def functions(m, state, inputs, clk, variables, z):
    driver, flops = {}, {}
    def pin(c, key):
        v = c['connections'][key]
        require(len(v) == 1, 'Expected scalar gate')
        return v[0]
    for gate in m['cells'].values():
        op = gate['type']
        if op == '$scopeinfo':
            continue
        require(op in ('$_AND_', '$_OR_', '$_XOR_', '$_MUX_', '$_NOT_', '$_DFF_P_'),
                'Unsupported Yosys cell ' + op)
        q = pin(gate, 'Q' if op == '$_DFF_P_' else 'Y')
        require(q not in driver and q not in flops, 'Multiple drivers')
        if op == '$_DFF_P_':
            flops[q] = (pin(gate, 'C'), pin(gate, 'D'))
        else:
            driver[q] = gate
    require(len(flops) == len(state) and set(flops) == set(state), 'Incomplete state correspondence')
    require((not flops or clk in inputs) and len(inputs) == len(set(inputs.values())),
            'Broken input/clock interface')
    memo = {bit:variables['i_'+k] for k,bit in inputs.items()}
    memo.update({bit:variables['s_'+str(i)] for i,bit in enumerate(state)})
    memo['0'],memo['1'] = z.BoolVal(False),z.BoolVal(True)
    active = set()
    def expr(bit):
        if bit in memo:
            return memo[bit]
        require(bit in driver and bit not in active, 'Unknown, undriven or cyclic input')
        active.add(bit)
        gate = driver[bit]
        def x(k):
            return expr(pin(gate,k))
        a = x('A')
        op = gate['type']
        if op == '$_NOT_': v = z.Not(a)
        elif op == '$_AND_': v = z.And(a,x('B'))
        elif op == '$_OR_': v = z.Or(a,x('B'))
        elif op == '$_XOR_': v = z.Xor(a,x('B'))
        else: v = z.If(x('S'),x('B'),a)
        active.remove(bit)
        memo[bit] = v
        return v
    for clock in {c for c,d in flops.values()}:
        polarity, seen = 0, set()
        while clock != inputs[clk]:
            require(clock not in seen and clock in driver and driver[clock]['type']=='$_NOT_',
                    'Unsupported clock logic')
            seen.add(clock)
            clock = pin(driver[clock], 'A')
            polarity ^= 1
        require(not polarity, 'Clock polarity mismatch')
    funcs = {'next_'+str(i):expr(flops[q][1]) for i,q in enumerate(state)}
    funcs.update({'port_'+k:expr(bit) for k,bit in ports(m,'output').items()})
    return funcs


def prove(gold, gate, config, timeout, z, mapped_state=None):
    ref_inputs,impl_inputs = ports(gold, 'input'),ports(gate, 'input')
    require(ref_inputs.keys() == impl_inputs.keys(), 'Input mismatch')
    state = []
    for name in config['state_lsb_first']:
        ref = gold['netnames'][name]
        require(not ref.get('upto') and not ref.get('offset'), 'State direction')
        state.extend(ref['bits'])
    names = mapped_state if mapped_state is not None else ['sf_q'+str(i) for i in range(len(state))]
    require(len(names) == len(state) and all(len(gate['netnames'][n]['bits']) == 1 for n in names),
            'Invalid mapped state bits')
    mapped = [gate['netnames'][n]['bits'][0] for n in names]
    variables = {'i_'+k:z.Bool('i_'+k) for k in ref_inputs}
    variables.update({'s_'+str(i):z.Bool('s_'+str(i)) for i in range(len(state))})
    a = functions(gold,state,ref_inputs,config['clock'],variables,z)
    b = functions(gate,mapped,impl_inputs,config['clock'],variables,z)
    require(a.keys()==b.keys() and len(a)>len(state), 'Output mismatch or no outputs')
    result = dict(inputs=len(ref_inputs),outputs=len(a)-len(state),state_bits=len(state),
                  comparisons=len(a),clock=config['clock'],proved=0)
    solver = z.SolverFor('QF_FD')
    solver.set(timeout=timeout*1000)
    mismatch = {k:z.Xor(a[k],b[k]) for k in a}
    miter = z.Or(*mismatch.values())
    solver.add(miter)
    try:
        from pysat.solvers import Cadical195
    except ImportError:
        Cadical195 = None
    if Cadical195 is not None:
        # A single disjunction includes every output and every next-state bit.
        # Never project away an unknown cone. The SAT case also gets a concrete
        # witness in terms of the original port and state names from Z3.
        goal = z.Goal()
        goal.add(miter)
        cnf = z.Then('simplify','tseitin-cnf')(goal)
        require(len(cnf)==1,'Ambiguous SAT subproblems')
        dimacs=cnf[0].dimacs()
        lines=[s.split() for s in dimacs.splitlines() if s and not s.startswith('c')]
        require(lines and lines[0][:2]==['p','cnf'] and int(lines[0][3])==len(lines)-1
                and all(c[-1]=='0' for c in lines[1:]), 'Truncated SAT problem')
        clauses=[[int(v) for v in c[:-1]] for c in lines[1:]]
        result.update(cnf_sha256=sha(dimacs.encode()),clauses=len(clauses))
        with Cadical195(bootstrap_with=clauses) as sat:
            sat.conf_budget(3000000)
            answer = sat.solve_limited()
        if answer is False:
            return dict(result,status='EQUIVALENT',proved=len(a),solver_result='unsat',
                        solver='CaDiCaL 1.9.5 via PySAT and Z3 Tseitin')
    result['solver']='Z3 QF_FD'
    status = solver.check()
    if status == z.unsat:
        result.update(status='EQUIVALENT',proved=len(a),solver_result='unsat')
    elif status == z.sat:
        model = solver.model()
        def flag(expr):
            return z.is_true(model.eval(expr,model_completion=True))
        result.update(status='NOT_EQUIVALENT',solver_result='sat',
                      counterexample={k:int(flag(v)) for k,v in variables.items()},
                      mismatches=[k for k,v in mismatch.items() if flag(v)])
    else:
        result.update(status='INCONCLUSIVE',solver_result='unknown',reason=solver.reason_unknown())
    return result


def setup_engine():
    bundled = Path(__file__).resolve().parents[2] / 'tools/formal'
    if bundled.is_dir():
        if str(bundled) not in sys.path:
            sys.path.insert(0, str(bundled))
        # The launcher starts a second interpreter. Bind it to this install
        # and do not allow an executable in the project to shadow the tool.
        os.environ['PYTHONPATH'] = str(bundled)
        for name in ('yosys', 'yowasp-yosys'):
            tool = bundled / 'bin' / (name + ('.exe' if os.name == 'nt' else ''))
            if tool.is_file() and os.access(tool, os.X_OK):
                return str(tool)
        raise ValueError('Incomplete bundled compiler installation')
    engine = shutil.which('yosys') or shutil.which('yowasp-yosys')
    require(engine and Path(engine).is_absolute() and Path(engine).parent != Path.cwd(),
            'Install yosys or yowasp-yosys')
    return engine


def run(db, profile, out):
    engine = setup_engine()
    import z3
    db=db.resolve(strict=True)
    require(not out.resolve().is_relative_to(db),'Choose a separate proof directory')
    config_raw=profile.read_bytes()
    config=json.loads(config_raw)
    require(config['schema']=='siliconforge.state-map.v1' and ID.fullmatch(config['top']) and
            isinstance(config['state_lsb_first'], list), 'Expected a state map')
    top=config['top']
    previous=None
    revisions=[]
    for i in range(5):
        raw=(db/f'r{i}'/'manifest.json').read_bytes()
        m=json.loads(raw)
        require(m['revision']==i and m.get('parent')==previous and m['schema']=='siliconforge.revision.v1',
                'Broken database history')
        previous=sha(raw)
        revisions.append(m)
    p=json.loads(asset(db,0,revisions[0],'inputs/project.json'))
    rtl=asset(db,0,revisions[0],'inputs/'+p['rtl'])
    mapped=asset(db,4,revisions[4],'artifacts/mapped.v')
    library=asset(db,0,revisions[0],'timing-library.json')
    require(sha(rtl)==p['sha256'][p['rtl']] and sha(library)==p['timing']['library_sha256'],
            'Inconsistent RTL or cell library digest')
    for source in (rtl, mapped):
        standalone_source(source)
    out.mkdir(parents=True)
    models=library_models(json.loads(library)).encode()
    (out/'gold.v').write_bytes(rtl)
    (out/'gate.v').write_bytes(models+mapped)
    gold,gate=[lower(engine,out,n,top) for n in ('gold','gate')]
    result=prove(gold,gate,config,300,z3)
    result.update(schema='siliconforge.formal.v1',top=top,domain='two_state_single_clock_transition',
                  binding=dict(stream_head=previous,rtl_sha256=sha(rtl),mapped_sha256=sha(mapped),
                               library_sha256=sha(library),model_sha256=sha(models),state_map_sha256=sha(config_raw)),
                  yosys=Path(engine).name,z3=z3.get_version_string(),release_allowed=False,
                  limitations=['State correspondence supplied by the operator','No X or Z semantics, delays, power or analog behavior',
                               'Proof uses declared primitive truth tables and positive-edge DFFs'])
    with (out/'manifest.json').open('x',encoding='utf8') as f:
        json.dump(result,f,indent=2,sort_keys=True,allow_nan=False)
    return result


if __name__=='__main__':
    cli=argparse.ArgumentParser(description=__doc__)
    for key in ('db','profile','out'):
        cli.add_argument(key,type=Path)
    args=cli.parse_args()
    try:
        print(json.dumps(run(args.db,args.profile,args.out),allow_nan=False))
    except (KeyError,ValueError,TypeError,ImportError,OSError,subprocess.SubprocessError) as e:
        print('Formal proof incomplete: '+str(e)[:200],file=sys.stderr)
        sys.exit(2)
