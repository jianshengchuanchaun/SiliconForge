"""Public, synthetic checks for licensed output import and synchronous proofs."""
import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from sf_signoff import formal, pex, xact
from test_sf_reports import lvs

try:
    import z3
except ImportError:
    z3=None


def cell(op,**pins):
    return {'type':'$_'+op+'_','connections':{k:[v] for k,v in pins.items()}}


def design(neg=False):
    ports={'clk':('input',2),'en':('input',3),'out':('output',4)}
    return dict(ports={k:dict(direction=v[0],bits=[v[1]]) for k,v in ports.items()},
                netnames={'sf_q0':{'bits':[4]},'reg0':{'bits':[4]}},
                cells={'a':cell('XOR' if neg else 'AND',A=3,B=4,Y=5),
                       'ff':cell('DFF_P',C=2,D=5,Q=4)})


class IndependentProof(unittest.TestCase):
    @unittest.skipIf(z3 is None,'Z3 is an optional external analysis tool')
    def test_full_transition_and_mutated_gate(self):
        cfg=dict(state_lsb_first=['reg0'],clock='clk')
        ok=formal.prove(design(),design(),cfg,10,z3)
        self.assertEqual((ok['status'],ok['proved']),('EQUIVALENT',2))
        bad=formal.prove(design(),design(True),cfg,10,z3)
        self.assertEqual(bad['status'],'NOT_EQUIVALENT')
        self.assertIn('next_0',bad['mismatches'])
        self.assertIn('i_en',bad['counterexample'])
        wrong=design()
        wrong['cells']['ff']['connections']['C']=[3]
        with self.assertRaises(ValueError):
            formal.prove(design(),wrong,cfg,10,z3)
        with self.assertRaises(ValueError):
            formal.prove(design(),design(),dict(cfg,state_lsb_first=[]),10,z3)

    def test_unknown_or_inconsistent_cell_kind(self):
        def lib(kind):
            return dict(cells={'G':dict(inputs={'a':0,'b':0},output='z',kind=kind)})
        self.assertRaises(ValueError,formal.library_models,dict(corners=[lib('UNKNOWN')]))
        self.assertRaises(ValueError,formal.library_models,dict(corners=[lib('AND2'),lib('XOR2')]))


class ExtractionReceipt(unittest.TestCase):
    def test_import_requires_matching_files_and_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            journal=root/'extract.log'
            sp=root/'block.sp'
            journal.write_bytes(b'completed')
            sp.write_bytes(b'* Synthetic net\nR1 n n:1 12\nC1 n:1 0 2f\n.end\n')
            binding={'verify_head':'a'*64,'run_id':'sf-synthetic','checked_sha256':'b'*64}
            receipt=dict(schema='siliconforge.pex-run.v1',binding=binding,engine='synthetic',
                         release_allowed=False,exit_code=0,lvs='CORRECT',format='SPICE',corner='typ',
                         deck_sha256='0'*64,technology_sha256='1'*64,log=journal.name,log_sha256=pex.digest(journal),
                         netlist=sp.name,netlist_sha256=pex.digest(sp))
            path=root/'receipt.json'
            path.write_text(json.dumps(receipt))
            with patch.object(pex,'verified',return_value=binding):
                got=pex.run(root/'db',path,root/'out')
                self.assertEqual(got['status'],'EXTRACTED')
                self.assertFalse(got['release_allowed'] or got['sta_backannotated'])
                sp.write_bytes(b'changed')
                self.assertRaises(ValueError,pex.run,root/'db',path,root/'bad')
            with patch.object(pex,'verified',return_value={'run_id':'changed'}):
                self.assertRaises(ValueError,pex.run,root/'db',path,root/'bad')
            self.assertFalse((root/'bad').exists())

    def test_receipt_no_traversal(self):
        self.assertRaises(ValueError,pex.safe,Path.cwd(),'../file','0'*64)
        self.assertRaises(ValueError,pex.safe,Path.cwd(),'absolute:/file','0'*64)


class AuthorizedExtraction(unittest.TestCase):
    """Only the external process is mocked. Verify r0..r6, parse and import real files."""

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.db = self.root / 'db'
        self.plan = self.root / 'plan.json'
        self.exe = self.root / 'fake-tool'
        self.deck = self.root / 'rules.tvf'
        self.asset = self.root / 'stack.cfg'
        self.exe.write_bytes(b'not an executable')
        self.deck.write_bytes(b'synthetic deck')
        self.asset.write_bytes(b'synthetic stack')
        self.report = lvs().replace("'SOURCE'", "'DEMO'").replace(' DEMO SOURCE', ' DEMO DEMO')
        self.revisions()
        self.plan_data = dict(
            schema='siliconforge.xact-plan.v1', release_allowed=False,
            binding=pex.verified(self.db), calibre=str(self.exe), calibre_sha256=pex.digest(self.exe),
            deck=self.deck.name, deck_sha256=pex.digest(self.deck),
            assets={str(self.asset): pex.digest(self.asset)}, environment={'TECH_ENV': 'synthetic'},
            cpus=2, netlist='demo.dspf', corner='nominal', format='DSPF')
        self.pin = self.write_plan()
        self.netlist = (b'*|DSPF 1.5\n*|DESIGN "DEMO"\n.SUBCKT DEMO a b\n'
                        b'*|NET a 2f\nR1 a a:1 12\nC1 a:1 0 1.5f\nC2 a:1 b 0.5f\n'
                        b'*|NET b 2.5f\nR2 b b:1 4\nC3 b:1 0 2f\n.ENDS DEMO\n')
        self.codes = {'lvs': 0, 'xact': 0}
        self.change = lambda stage, cwd: None
        runner = patch.object(xact.subprocess, 'run', side_effect=self.process)
        self.mock = runner.start()
        self.addCleanup(runner.stop)

    def revisions(self):
        head = None
        for rev in range(7):
            folder = self.db / ('r' + str(rev))
            folder.mkdir(parents=True)
            manifest = dict(schema='siliconforge.revision.v1', revision=rev, parent=head)
            if rev == 0:
                (folder/'inputs').mkdir()
                tech = folder/'inputs/tech.json'
                tech.write_text(json.dumps(dict(supply=['GND','VCC'], bodies={'NW':1,'PW':2})))
                tech_pin = pex.digest(tech)
                manifest.update(stage='init', data=dict(project_sha256='a'*64),
                                files={'inputs/tech.json':tech_pin})
            if rev == 4:
                (folder/'artifacts').mkdir()
                gds = folder/'artifacts/layout.gds'
                gds.write_bytes(b'synthetic routed layout')
                self.routed_pin = pex.digest(gds)
                summary = dict(layout_sha256=self.routed_pin, top='DEMO')
                stream = folder/'artifacts/result.json'
                stream.write_text(json.dumps(dict(**summary, project_sha256='a'*64, ports=['a','b'],
                                                  release_allowed=False, input_sha256={'tech.json':tech_pin})))
                manifest.update(stage='stream',
                                data=dict(release_allowed=False, layout_sha256=self.routed_pin,
                                          summary=summary, project_sha256='a'*64),
                                files={'artifacts/layout.gds':self.routed_pin, 'artifacts/result.json':pex.digest(stream)})
            if rev == 6:
                (folder/'input.gds').write_bytes(b'synthetic gds')
                (folder/'source.cdl').write_bytes(
                    b'* synthetic cdl\n.SUBCKT INV a b\nR1 a b 1\n.ENDS\n'
                    b'.SUBCKT DRV a b\nX1 a b INV\n.ENDS DRV\n'
                    b'.SUBCKT DEMO a b GND VCC NW PW\nX2 a b DRV\n.ENDS DEMO\n.END\n')
                inputs = {p:pex.digest(folder/p) for p in ('input.gds', 'source.cdl')}
                status = dict(lvs='PASS', lvs_count=0, source_sha256=inputs['source.cdl'],
                              run_id='sf-unit-test', stack='demo', stack_confirmed=False)
                report = dict(release_allowed=False, outcome='CHECKED', cell='DEMO',
                              input_sha256=inputs, run_id=status['run_id'], kit={'stack':'demo'},
                              checked=dict(lvs=dict(status='PASS', count=0), layout_sha256=inputs['input.gds']))
                (folder/'result.json').write_text(json.dumps(report))
                manifest.update(stage='verify', files={**inputs, 'result.json':pex.digest(folder/'result.json')},
                                data=dict(verification=status, release_allowed=False,
                                          checked_sha256=inputs['input.gds']))
                fill = folder/'fill-report.json'
                fill.write_text(json.dumps(dict(before=self.routed_pin, after=inputs['input.gds'],
                                                release_allowed=False)))
                (folder/'checked').mkdir()
                later = folder/'checked/lvs.report'
                later.write_text(self.report+'\n', encoding='ascii')
                manifest['files'].update({'fill-report.json':pex.digest(fill),'checked/lvs.report':pex.digest(later)})
                manifest['data'].update(summary=summary, layout_sha256=self.routed_pin, project_sha256='a'*64)
            path = folder/'manifest.json'
            path.write_text(json.dumps(manifest))
            head = pex.digest(path)

    def write_plan(self):
        self.plan.write_text(json.dumps(self.plan_data))
        return pex.digest(self.plan)

    def process(self, argv, *, cwd, env, stdin, stdout, stderr, timeout):
        self.assertEqual(argv[0], str(self.exe))
        self.assertEqual(argv[-1], 'extract.tvf')
        self.assertIs(stdin, xact.subprocess.DEVNULL)
        self.assertIs(stderr, xact.subprocess.STDOUT)
        self.assertGreater(timeout, 0)
        self.assertEqual(env['TECH_ENV'], 'synthetic')
        self.assertEqual(pex.digest(cwd/'extract.tvf'), self.plan_data['deck_sha256'])
        stage = argv[1].lstrip('-')
        gate = self.plan_data.get('extraction_level') == 'gate'
        self.assertEqual((cwd/'cells.txt').exists(), gate)
        self.assertEqual((cwd/'source.cdl').read_bytes(), (self.db/'r6/source.cdl').read_bytes())
        if gate:
            self.assertEqual(pex.digest(cwd/'cells.txt'), self.plan_data['hcell_sha256'])
        if 'reference_change' in self.plan_data:
            self.assertEqual(pex.digest(cwd/'library.cdl'), self.plan_data['extraction_reference_sha256'])
        # Write plausible output even for a nonzero exit. The exit status must win.
        stdout.write(b'COMPLETED SUCCESSFULLY\n')
        if stage == 'lvs':
            gate_args = ['-hcell', 'cells.txt'] if gate else []
            self.assertEqual(argv[2:-1], ['-hier','-turbo','2', *gate_args, '-spice','svdb/design.sp'])
            (cwd/'lvs.report').write_text(self.report, encoding='ascii')
        else:
            gate_args = ['-xcell', 'cells.txt'] if gate else []
            self.assertEqual(argv[1:-1], ['-xact', *gate_args, '-rcc','-corner','all'])
            (cwd/self.plan_data['netlist']).write_bytes(self.netlist)
        self.change(stage, cwd)
        return xact.subprocess.CompletedProcess(argv, self.codes[stage])

    def execute(self, name='out', **options):
        return xact.run(self.db, self.plan, self.root/name, options.get('pin', self.pin),
                        options.get('authorized', True))

    def test_success_binds_plan_and_imports_rc(self):
        result = self.execute()
        self.assertEqual(self.mock.call_count, 2)
        run = self.root/'out/run'
        product = self.root/'out/pex'
        receipt = pex.obj(run/'receipt.json')
        self.assertEqual(receipt['binding'], pex.verified(self.db))
        for key, path in [('plan', self.plan), ('calibre', self.exe), ('deck', self.deck),
                          ('lvs_report', run/'lvs.report'), ('log', run/'xact.log'),
                          ('netlist', run/'demo.dspf')]:
            self.assertEqual(receipt[key+'_sha256'], pex.digest(path))
        tech = hashlib.sha256(json.dumps(self.plan_data['assets'], sort_keys=True).encode()).hexdigest()
        self.assertEqual(receipt['technology_sha256'], tech)
        self.assertEqual([(s['stage'], s['exit_code']) for s in receipt['steps']], [('lvs',0), ('xact',0)])
        for s in receipt['steps']:
            self.assertEqual(s['log_sha256'], pex.digest(run/(s['stage']+'.log')))
        self.assertEqual(result, pex.obj(product/'manifest.json'))
        self.assertEqual(result['receipt_sha256'], pex.digest(run/'receipt.json'))
        self.assertEqual(result['files']['net-rc.json'], pex.digest(product/'net-rc.json'))
        self.assertEqual((result['status'], result['nets'], result['resistors'],
                          result['capacitors']), ('EXTRACTED',2,2,3))
        self.assertAlmostEqual(result['resistance_ohm'], 16.)
        self.assertAlmostEqual(result['capacitance_ff'], 4.)
        self.assertAlmostEqual(result['coupling_ff'], .5)
        self.assertAlmostEqual(pex.obj(product/'net-rc.json')['a']['capacitance_ff'], 1.75)
        self.assertFalse(result['release_allowed'] or result['sta_backannotated'])
        self.assertEqual(result['human_approval'], 'PENDING')
        self.assertEqual(result['extraction_stage'], 'r6')
        self.assertEqual(result['extracted_layout_sha256'], receipt['binding']['checked_sha256'])
        self.assertEqual(result['scope'], 'external_rc_inventory')
        self.assertEqual(result['extraction_level'], 'flat')
        self.assertNotIn('hcell_sha256', result)

    def test_no_execution_without_explicit_authorization_and_pin(self):
        for opts in ({'authorized': False}, {'authorized': 'false'}, {'pin': '0'*64}, {'pin': ''}):
            with self.subTest(options=opts), self.assertRaises(ValueError):
                self.execute(**opts)
        self.mock.assert_not_called()
        self.assertFalse((self.root/'out').exists())

    def test_drift_before_launch(self):
        for p in (self.plan, self.exe, self.asset, self.deck, self.db/'r6/input.gds', self.db/'r1/manifest.json'):
            old = p.read_bytes()
            with self.subTest(path=p.name), self.assertRaises(ValueError):
                p.write_bytes(old+b' ')
                self.execute()
            p.write_bytes(old)
        self.plan_data['binding']['run_id'] = 'sf-another'
        with self.assertRaises(ValueError):
            self.execute(pin=self.write_plan())
        self.mock.assert_not_called()

    def test_lvs_must_be_complete_correct_and_for_this_cell(self):
        original = self.report
        for i, report in enumerate((original.replace('CORRECT', 'INCORRECT'),
                                    original.replace('DEMO', 'OTHER'), 'CORRECT DEMO DEMO\n',
                                    original.split('Total Elapsed')[0], original+'ERROR: stopped\n')):
            self.report = report
            with self.subTest(i=i), self.assertRaises(ValueError):
                self.execute(str(i))
            self.assertFalse((self.root/str(i)/'run/receipt.json').exists())
        self.assertEqual(self.mock.call_count, 5)
        self.assertTrue(all(c.args[0][1] == '-lvs' for c in self.mock.call_args_list))

    def test_nonzero_exit_rejects_forged_success(self):
        for stage in ('lvs', 'xact'):
            self.codes[stage] = 9
            with self.subTest(stage=stage), self.assertRaisesRegex(ValueError, 'Nonzero'):
                self.execute(stage)
            self.codes[stage] = 0
            run = self.root/stage/'run'
            trace = pex.obj(run/'execution.json')
            self.assertEqual(trace['steps'][-1]['exit_code'], 9)
            self.assertFalse((run/'receipt.json').exists())
            self.assertFalse((run.parent/'pex').exists())
        self.assertEqual(self.mock.call_count, 3)

    def test_drift_during_lvs_blocks_extraction(self):
        for i, path in enumerate([self.plan, self.asset, self.exe, self.deck]):
            old = path.read_bytes()
            self.change = lambda stage, cwd: path.write_bytes(b'changed')
            with self.subTest(path=path.name), self.assertRaises(ValueError):
                self.execute(str(i))
            path.write_bytes(old)
            self.assertFalse((self.root/str(i)/'run/receipt.json').exists())
        self.assertEqual(self.mock.call_count, 4)

    def test_reject_stale_or_altered_results(self):
        cases = [('lvs','demo.dspf'), ('xact','lvs.report'), ('xact','lvs.log'),
                 ('xact','input.gds'), ('xact','source.cdl'), ('xact','extract.tvf')]
        for i, (when, name) in enumerate(cases):
            def change(stage, cwd):
                if stage == when:
                    (cwd/name).write_bytes(b'changed')
            self.change = change
            with self.subTest(path=name), self.assertRaises(ValueError):
                self.execute(str(i))
            self.assertFalse((self.root/str(i)/'pex').exists())

    def test_reject_partial_netlist_or_rewritten_exit_code(self):
        self.netlist = self.netlist.split(b'.ENDS')[0]
        with self.assertRaises(ValueError):
            self.execute()
        self.assertFalse((self.root/'out/pex').exists())
        self.assertEqual(self.mock.call_count, 2)
        self.netlist += b'.ENDS DEMO\n'
        self.execute('valid')
        path = self.root/'valid/run/receipt.json'
        record = pex.obj(path)
        for code in (3, False, '0'):
            record['exit_code'] = code
            path.write_text(json.dumps(record))
            with self.subTest(code=code), self.assertRaises(ValueError):
                pex.run(self.db, path, self.root/'forged')
        self.assertFalse((self.root/'forged').exists())


    def test_import_checks_steps_even_when_overall_status_is_success(self):
        self.execute()
        path = self.root/'out/run/receipt.json'
        original = path.read_text()
        cases = {
            'missing': lambda r: r.pop('steps'),
            'null': lambda r: r.update(steps=None),
            'empty': lambda r: r.update(steps=[]),
            'one': lambda r: r['steps'].pop(),
            'extra': lambda r: r['steps'].insert(1, r['steps'][0]),
            'reverse': lambda r: r['steps'].reverse(),
            'missing code': lambda r: r['steps'][0].pop('exit_code'),
            'failed lvs': lambda r: r['steps'][0].update(exit_code=1),
            'failed xact': lambda r: r['steps'][1].update(exit_code=9),
            'failed status': lambda r: r.update(status='FAILED'),
            'aborted step': lambda r: r['steps'][1].update(status='ABORTED'),
            'lvs conflict': lambda r: r['steps'][0].update(lvs='INCORRECT'),
            'release conflict': lambda r: r['steps'][1].update(release_allowed=True),
            'binding type': lambda r: r['binding'].update(stack_confirmed=0),
            'bool': lambda r: r['steps'][1].update(exit_code=False),
            'string': lambda r: r['steps'][0].update(exit_code='0'),
            'float': lambda r: r['steps'][0].update(exit_code=0.),
            'missing pin': lambda r: r.pop('lvs_report_sha256'),
            'stale pin': lambda r: r['steps'][0].update(log_sha256='0'*64),
            'final log': lambda r: r.update(log='lvs.log'),
            'stale final': lambda r: r['steps'][1].update(log_sha256='0'*64),
            'wrong path': lambda r: r['steps'][0].update(log='../lvs.log'),
            'report name': lambda r: r.update(lvs_report='alt.report'),
            'clock reversed': lambda r: r['steps'][1].update(started=0),
            'incomplete clock': lambda r: r['steps'][0].pop('finished'),
            'different case': lambda r: r.update(engine=' Calibre  XACT ', steps=[]),
        }
        for name, change in cases.items():
            trial = json.loads(original)
            change(trial)
            path.write_text(json.dumps(trial))
            with self.subTest(case=name), self.assertRaises(ValueError):
                pex.run(self.db, path, self.root/'forged')
            self.assertFalse((self.root/'forged').exists())
        self.assertEqual(self.mock.call_count, 2)

    def test_import_reparses_original_lvs_even_with_matching_digest(self):
        self.execute()
        path = self.root/'out/run/receipt.json'
        receipt = pex.obj(path)
        report = path.parent/'lvs.report'
        for text in (self.report.replace('CORRECT', 'INCORRECT'), self.report.replace('DEMO', 'OTHER'),
                     'CORRECT DEMO DEMO\n', self.report.split('Total Elapsed')[0]):
            report.write_text(text, encoding='ascii')
            receipt['lvs_report_sha256'] = pex.digest(report)
            path.write_text(json.dumps(receipt))
            with self.subTest(report=text[:30]), self.assertRaisesRegex(ValueError, 'LVS did not match'):
                pex.run(self.db, path, self.root/'forged')
        report.unlink()
        with self.assertRaises(ValueError):
            pex.run(self.db, path, self.root/'forged')
        self.assertFalse((self.root/'forged').exists())

    def test_import_rechecks_staged_files_after_parsing(self):
        self.execute()
        path = self.root/'out/run/receipt.json'
        parse = pex.parse_netlist
        for changed in (path.parent/'lvs.log', path.parent/'xact.log', path.parent/'lvs.report',
                        self.db/'r6/input.gds'):
            old = changed.read_bytes()
            def mutate(*args):
                values = parse(*args)
                changed.write_bytes(old+b' ')
                return values
            with self.subTest(path=changed.name), patch.object(pex, 'parse_netlist', side_effect=mutate):
                with self.assertRaises(ValueError):
                    pex.run(self.db, path, self.root/'forged')
            changed.write_bytes(old)
            self.assertFalse((self.root/'forged').exists())

    def configure_gate(self, alternate=False):
        self.mapping = self.root/'mapping.txt'
        self.mapping.write_bytes(b'INV_A INV\nDRV DRV\n')
        self.plan_data.update(extraction_level='gate', hcell_file=self.mapping.name,
                              hcell_sha256=pex.digest(self.mapping))
        if alternate:
            self.reference = self.root/'library.cdl'
            self.original = (self.db/'r6/source.cdl').read_bytes()
            self.declaration = b'.SUBCKT EMPTY pin1 pin2\n*.PININFO pin1:B pin2:I\n.ENDS\n'
            self.reference.write_bytes(self.original.replace(b'.SUBCKT INV', self.declaration+b'.SUBCKT INV'))
            self.plan_data.update(extraction_reference_sha256=pex.digest(self.reference),
                                  reference_change='Restore one empty library declaration')
        self.pin = self.write_plan()

    def test_gate_mapping_and_optional_reference(self):
        for alternate in (False, True):
            self.configure_gate(alternate)
            result = self.execute(str(alternate))
            run = self.root/str(alternate)/'run'
            receipt = pex.obj(run/'receipt.json')
            self.assertEqual(pex.digest(run/'cells.txt'), pex.digest(self.mapping))
            self.assertEqual(receipt['steps'][0]['args'][4:6], ['-hcell', 'cells.txt'])
            self.assertEqual(receipt['steps'][1]['args'][1:3], ['-xcell', 'cells.txt'])
            for record in (receipt, result):
                self.assertEqual(record['extraction_level'], 'gate')
                self.assertEqual(record['hcell_file'], 'cells.txt')
                self.assertEqual(record['hcell_sha256'], pex.digest(self.mapping))
                self.assertEqual(record['hcell_count'], 2)
                self.assertEqual(record['binding']['source_sha256'], pex.digest(self.db/'r6/source.cdl'))
                if alternate:
                    self.assertEqual(record['extraction_reference_sha256'], pex.digest(self.reference))
                    self.assertEqual(record['reference_change'], self.plan_data['reference_change'])
                    self.assertNotEqual(record['binding']['source_sha256'], record['extraction_reference_sha256'])
                else:
                    self.assertNotIn('extraction_reference_sha256', record)
            replay = pex.run(self.db, run/'receipt.json', self.root/('replay'+str(alternate)))
            self.assertEqual(replay, result)
            self.assertFalse(result['release_allowed'] or result['sta_backannotated'])
        self.assertEqual(self.mock.call_count, 4)

    def test_invalid_gate_plan_never_launches(self):
        self.configure_gate()
        valid = self.plan_data.copy()
        for change in (dict(extraction_level='flat'), dict(extraction_level='unknown'),
                       dict(hcell_file='../mapping.txt'), dict(hcell_sha256='0'*64),
                       dict(hcell_count=1), dict(hcell_count=True), dict(hcell_file=None)):
            self.plan_data = dict(valid, **change)
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.execute(pin=self.write_plan())
        self.plan_data = valid
        for rows in (b'', b'\n', b'INV\n', b'INV INV extra\n', b'INV /tmp/path\n', b'DEMO DEMO\n',
                     b'INV INV\ninv DRV\n', b'INV INV\nX INV\n', b'INV UNKNOWN\n', b'INV\x00 INV\n'):
            self.mapping.write_bytes(rows)
            self.plan_data['hcell_sha256'] = pex.digest(self.mapping)
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                self.execute(pin=self.write_plan())
        self.mock.assert_not_called()
        self.assertFalse((self.root/'out').exists())

    def test_reference_requires_exactly_one_empty_outer_declaration(self):
        self.configure_gate(True)
        data = self.reference.read_bytes()
        bad = [data.replace(b'R1 a b 1', b'R1 a b 9'), data.replace(b'EMPTY', b'Inv'),
               data.replace(b'EMPTY pin1 pin2', b'EMPTY pin1 pin2\rM1 gate drain source bulk model'),
               data.replace(b'pin2:I', b'pinX:I'), data.replace(b'*.PININFO', b'M1 d g s b device\n*.PININFO'),
               data.replace(b'.ENDS\n', b'.ENDS DIFFERENT\n', 1), data.replace(b'pin1 pin2', b'pin1 pin1'),
               data+self.declaration, self.original+self.declaration,
               self.original.replace(b'R1', self.declaration+b'R1'),
               self.original.replace(b'.SUBCKT DEMO', b'.INCLUDE aux.cdl\n.SUBCKT DEMO')]
        for n, raw in enumerate(bad):
            self.reference.write_bytes(raw)
            self.plan_data['extraction_reference_sha256'] = pex.digest(self.reference)
            with self.subTest(n=n), self.assertRaises(ValueError):
                self.execute(pin=self.write_plan())
        self.reference.write_bytes(data)
        self.plan_data['extraction_reference_sha256'] = pex.digest(self.reference)
        self.plan_data.pop('reference_change')
        with self.assertRaises(ValueError):
            self.execute(pin=self.write_plan())
        self.mock.assert_not_called()

    def test_gate_artifacts_checked_at_both_stages(self):
        n = 0
        for when in ('lvs', 'xact'):
            for name in ('cells.txt', 'library.cdl', 'mapping.txt'):
                self.configure_gate(True)
                def alter(stage, cwd):
                    if stage == when:
                        (self.mapping if name == 'mapping.txt' else cwd/name).write_bytes(b'changed')
                self.change = alter
                n += 1
                with self.subTest(stage=when, name=name), self.assertRaises(ValueError):
                    self.execute(str(n))
                self.assertFalse((self.root/str(n)/'run/receipt.json').exists())
        self.assertEqual(self.mock.call_count, 9)

    def test_gate_import_checks_commands_map_and_reference_independently(self):
        self.configure_gate(True)
        self.execute()
        path = self.root/'out/run/receipt.json'
        original = path.read_text()
        def change_map_arg(r):
            r['steps'][0]['args'][5] = 'other.txt'
        for change in (lambda r:r.pop('hcell_sha256'), lambda r:r.pop('hcell_file'),
                       lambda r:r.pop('hcell_count'), lambda r:r.update(hcell_count=3),
                       lambda r:r.update(hcell_count=2.), lambda r:r.update(hcell_file='other.txt'),
                       lambda r:r.update(engine='other'), lambda r:r.update(extraction_level='flat'),
                       lambda r:r.pop('reference_change'), lambda r:r.pop('extraction_reference_sha256'),
                       lambda r:r['steps'][0].pop('args'), lambda r:r['steps'][1].update(args=['-xact']),
                       change_map_arg):
            trial = json.loads(original)
            change(trial)
            path.write_text(json.dumps(trial))
            with self.subTest(case=trial), self.assertRaises(ValueError):
                pex.run(self.db, path, self.root/'bad')
        trial = json.loads(original)
        ref = path.parent/'library.cdl'
        ref.write_bytes(ref.read_bytes().replace(b'R1 a b 1', b'R1 a b 99'))
        trial['extraction_reference_sha256'] = pex.digest(ref)
        path.write_text(json.dumps(trial))
        with self.assertRaises(ValueError):
            pex.run(self.db, path, self.root/'bad')
        ref.write_bytes(self.reference.read_bytes())
        path.write_text(original)
        parse = pex.parse_netlist
        for item in (path.parent/'cells.txt', ref):
            old = item.read_bytes()
            def alter(*args):
                results = parse(*args)
                item.write_bytes(old+b' ')
                return results
            with patch.object(pex, 'parse_netlist', side_effect=alter), self.assertRaises(ValueError):
                pex.run(self.db, path, self.root/'bad')
            item.write_bytes(old)
        self.assertFalse((self.root/'bad').exists())
        self.assertEqual(self.mock.call_count, 2)

    def routed_receipt(self):
        """Create independent r4 evidence. This does not use the r6 extraction adapter."""
        self.configure_gate(True)
        work = self.root/'routed'
        work.mkdir()
        (work/'library.cdl').write_bytes(self.reference.read_bytes())
        (work/'cells.txt').write_bytes(self.mapping.read_bytes())
        (work/'lvs.report').write_text(self.report, encoding='ascii')
        (work/'demo.dspf').write_bytes(self.netlist)
        steps = []
        for stage, args in (
            ('lvs', ['-lvs','-hier','-turbo','2','-hcell','cells.txt','-spice','svdb/design.sp']),
            ('xact', ['-xact','-xcell','cells.txt','-rcc','-corner','all']),
        ):
            log = work/(stage+'.log')
            log.write_bytes(b'Routed trial '+stage.encode())
            steps.append(dict(stage=stage, args=args, exit_code=0, log_sha256=pex.digest(log)))
        binding = pex.verified(self.db)
        record = dict(schema='siliconforge.pex-run.v1', binding=binding, engine='Calibre xACT',
                      format='DSPF', corner='nominal', release_allowed=False, lvs='CORRECT', exit_code=0,
                      deck_sha256=pex.digest(self.deck), technology_sha256=pex.digest(self.asset),
                      netlist='demo.dspf', netlist_sha256=pex.digest(work/'demo.dspf'),
                      log='xact.log', log_sha256=pex.digest(work/'xact.log'), steps=steps,
                      lvs_report_sha256=pex.digest(work/'lvs.report'), extraction_level='gate',
                      hcell_file='cells.txt', hcell_sha256=pex.digest(work/'cells.txt'), hcell_count=2,
                      extraction_reference_sha256=pex.digest(work/'library.cdl'),
                      reference_change=self.plan_data['reference_change'], extraction_stage='r4',
                      extracted_layout_sha256=self.routed_pin, excluded_nets=['VCC','NW','PW','GND'],
                      inputs={'input.gds':self.routed_pin, 'source.cdl':binding['source_sha256']})
        path = work/'receipt.json'
        path.write_text(json.dumps(record))
        return path

    def test_routed_inventory_requires_explicit_mode_and_separate_scope(self):
        path = self.routed_receipt()
        with self.assertRaises(ValueError):
            pex.run(self.db, path, self.root/'default')
        self.assertFalse((self.root/'default').exists())
        got = pex.run(self.db, path, self.root/'pre', routed=True)
        self.assertEqual(got, pex.obj(self.root/'pre/manifest.json'))
        self.assertEqual(got['binding'], pex.verified(self.db))
        self.assertNotEqual(got['binding']['checked_sha256'], got['extracted_layout_sha256'])
        self.assertEqual(got['scope'], 'external_routed_signal_rc_inventory')
        self.assertEqual(got['extraction_stage'], 'r4')
        self.assertEqual(got['extracted_layout_sha256'], self.routed_pin)
        self.assertEqual(got['excluded_nets'], ['VCC','NW','PW','GND'])
        self.assertEqual(got['lvs_report_sha256'], pex.digest(path.parent/'lvs.report'))
        self.assertEqual((got['resistance_ohm'], got['capacitance_ff']), (16., 4.))
        self.assertFalse(got['sta_backannotated'] or got['release_allowed'])
        self.mock.assert_not_called()

    def test_routed_rejects_wrong_revision_exclusions_and_failed_steps(self):
        path = self.routed_receipt()
        original = path.read_text()
        filled = pex.verified(self.db)['checked_sha256']
        for change in (
            lambda r:r.pop('extraction_stage'), lambda r:r.pop('extracted_layout_sha256'),
            lambda r:r.update(extracted_layout_sha256=filled), lambda r:r.update(extraction_stage='r6'),
            lambda r:r.update(revision='r6'), lambda r:r.update(extraction_level='flat'),
            lambda r:r.update(scope='external_rc_inventory'), lambda r:r.update(engine='other'),
            lambda r:r.pop('excluded_nets'), lambda r:r.update(excluded_nets='VCC NW PW GND'),
            lambda r:r.update(excluded_nets=['VCC','NW','PW','a']),
            lambda r:r.update(excluded_nets=['VCC','PW','GND','GND']),
            lambda r:r.update(excluded_nets=['VCC','NW','PW','GND','b']),
            lambda r:r['inputs'].update({'input.gds':filled}),
            lambda r:r['inputs'].update({'source.cdl':r['extraction_reference_sha256']}),
            lambda r:r['steps'][0].update(exit_code=2), lambda r:r['steps'][1].update(exit_code=False),
            lambda r:r.update(lvs='INCORRECT'), lambda r:r.pop('lvs_report_sha256'),
        ):
            trial = json.loads(original)
            change(trial)
            path.write_text(json.dumps(trial))
            with self.subTest(case=change), self.assertRaises(ValueError):
                pex.run(self.db, path, self.root/'bad', routed=True)
        record = json.loads(original)
        report = path.parent/'lvs.report'
        for raw in ((self.db/'r6/checked/lvs.report').read_bytes(),
                    self.report.replace('CORRECT','INCORRECT').encode()):
            report.write_bytes(raw)
            record['lvs_report_sha256'] = pex.digest(report)
            path.write_text(json.dumps(record))
            with self.assertRaises(ValueError):
                pex.run(self.db, path, self.root/'bad', routed=True)
        self.assertFalse((self.root/'bad').exists())
        self.mock.assert_not_called()

    def test_routed_rechecks_original_stream_and_fill_after_parsing(self):
        path = self.routed_receipt()
        parse = pex.parse_netlist
        for name in ('r4/artifacts/layout.gds','r4/artifacts/result.json','r4/manifest.json',
                     'r6/fill-report.json','r0/inputs/tech.json'):
            item = self.db/name
            old = item.read_bytes()
            def alter(*args):
                rc = parse(*args)
                item.write_bytes(old+b' ')
                return rc
            with self.subTest(file=name), patch.object(pex, 'parse_netlist', side_effect=alter), \
                    self.assertRaises(ValueError):
                pex.run(self.db, path, self.root/'bad', routed=True)
            item.write_bytes(old)
        self.assertFalse((self.root/'bad').exists())
        self.mock.assert_not_called()

    def test_routed_rejects_wrong_fill_even_after_rebinding_r6(self):
        path = self.routed_receipt()
        fill = self.db/'r6/fill-report.json'
        fill.write_text(json.dumps(dict(pex.obj(fill), before='0'*64)))
        manifest = self.db/'r6/manifest.json'
        data = pex.obj(manifest)
        data['files']['fill-report.json'] = pex.digest(fill)
        manifest.write_text(json.dumps(data))
        path.write_text(json.dumps(dict(pex.obj(path), binding=pex.verified(self.db))))
        with self.assertRaisesRegex(ValueError, 'fill transition'):
            pex.run(self.db, path, self.root/'bad', routed=True)
        self.assertFalse((self.root/'bad').exists())

    def test_other_engine_with_steps_must_also_prove_all_stages(self):
        self.execute()
        path = self.root/'out/run/receipt.json'
        receipt = pex.obj(path)
        receipt.update(engine='other', log='extract.log')
        receipt['steps'][1]['stage'] = 'extract'
        (path.parent/'extract.log').write_bytes((path.parent/'xact.log').read_bytes())
        path.write_text(json.dumps(receipt))
        self.assertEqual(pex.run(self.db, path, self.root/'generic')['status'], 'EXTRACTED')
        receipt['steps'][1]['exit_code'] = 1
        path.write_text(json.dumps(receipt))
        with self.assertRaises(ValueError):
            pex.run(self.db, path, self.root/'forged')
        self.assertFalse((self.root/'forged').exists())


if __name__=='__main__':
    unittest.main()