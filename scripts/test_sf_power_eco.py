"""Synthetic pinned IR evidence and one-step power ECO regression tests."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from sf_signoff import power_eco as eco


def save(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data if isinstance(data, bytes) else eco.encode(data))
    return eco.sha(path.read_bytes())


def read(path):
    return json.loads(path.read_bytes())


class PowerEco(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.db, self.power = self.root / 'db', self.root / 'power'
        self.plan, self.out = self.root / 'plan.json', self.root / 'new'
        r0, r4 = self.db / 'r0', self.db / 'r4'
        tech = dict(schema='siliconforge.fabric.v1', grid=2, ring=40, ring_gap=72,
                    stripe_offsets=[50, 150], supply=['G', 'P'], dbu_per_micron=1000,
                    metals=[[1, 0], [2, 0], [3, 0], [4, 0]], vias=[[5, 0], [6, 0], [7, 0]])
        files = {'lib/cell.gds': b'cell', 'top.v': b'RTL', 'map.json': b'{}',
                 'tech.json': eco.encode(tech)}
        timing = {'constraints.sdc': b'clock', 'timing-library.json': b'{}'}
        proj = dict(schema='siliconforge.rtl-project.v1', rtl='top.v', map='map.json',
                    library='lib/cell.gds', tech='tech.json',
                    sha256={n: eco.sha(d) for n, d in files.items()},
                    timing=dict(library='corners.json', sdc='top.sdc',
                                library_sha256=eco.sha(b'{}'), sdc_sha256=eco.sha(b'clock')))
        files['project.json'] = eco.encode(proj)
        first = {'inputs/' + n: save(r0 / 'inputs' / n, d) for n, d in files.items()}
        first.update({n: save(r0 / n, d) for n, d in timing.items()})
        last = {'artifacts/layout.gds': save(r4 / 'artifacts/layout.gds', b'stream'),
                'artifacts/build.json': save(r4 / 'artifacts/build.json', b'{}')}
        data = dict(project_sha256=first['inputs/project.json'], release_allowed=False,
                    layout_sha256=last['artifacts/layout.gds'])
        head = None
        for i, stage in enumerate(['init', 'synth', 'place', 'route', 'stream']):
            head = save(self.db / f'r{i}' / 'manifest.json',
                        dict(schema='siliconforge.revision.v1', revision=i, parent=head, stage=stage,
                             data=data, files={0: first, 4: last}.get(i, {})))
        self.binding = dict(stage='stream', stream_head=head, project_sha256=data['project_sha256'],
                            layout_sha256=data['layout_sha256'], tech_sha256=first['inputs/tech.json'])
        self.profile = dict(schema='siliconforge.power-profile.v1', scenario='toy', nominal_v=1,
                            max_drop_mv=40, current_ua={'U': 500}, positive='P', return_net='G',
                            sources_dbu={'P': [[10, 20]], 'G': [[10, 30]]},
                            layout_sha256=data['layout_sha256'],
                            metal=[dict(layer=k, width_dbu=40) for k in tech['metals']])
        self.prepare()

    def prepare(self, drop=50, em=0):
        def grid(net, y):
            return dict(net=net, relative_kcl_residual=0, em_violations=em if net == 'P' else 0,
                        sources=[dict(xy_dbu=[10, y], current_ma=0.5)])

        profile = save(self.power / 'profile.json', self.profile)
        flags = dict(estimated=True, release_allowed=False, binding=dict(self.binding, profile_sha256=profile))
        cell = dict(instance='U', load_ua=500, total_drop_mv=drop, ir_violation=drop > 40,
                    supply_loss_mv=drop / 2, ground_rise_mv=drop / 2, effective_v=1 - drop / 1000)
        points = save(self.power / 'points.json', dict(schema='siliconforge.power-points.v1',
                      cells=[cell], em_markers=[{}] * em, **flags))
        summary = dict(schema='siliconforge.power.v1', scope='static_dc_standard_cell_grid',
                       scenario='toy', nominal_v=1, ir_limit_mv=40, dbu_per_micron=1000,
                       waivers_applied=0, human_approval='PENDING', active_loads=1,
                       total_current_ma=0.5, max_drop_mv=drop, ir_violations=int(drop > 40),
                       em_violations=em, max_em_utilization=1.1 if em else 0.5,
                       status='ESTIMATED_VIOLATIONS' if drop > 40 or em else 'ESTIMATED_WITHIN_LIMITS',
                       supply=grid('P', 20), files={'profile.json': profile, 'points.json': points}, **flags)
        summary['return'] = grid('G', 30)
        pin = save(self.power / 'manifest.json', summary)
        save(self.plan, dict(schema='siliconforge.power-eco-plan.v1', power_manifest_sha256=pin,
                             allowed_ring_dbu=[38, 42, 48, 64, 72, 88]))

    def execute(self):
        return eco.run(self.db, self.plan, self.out)

    def series(self, resistance):
        # A single active instance draws 500 uA, split 100/100/300.
        profile = read(self.power / 'profile.json')
        report = read(self.power / 'manifest.json')
        points = read(self.power / 'points.json')
        profile.pop('current_ua')
        profile.pop('sources_dbu')
        layers = [[i, 0] for i in range(1, 8)]
        profile.update(schema='siliconforge.power-profile.v2',
                       metal=[dict(layer=k, width_dbu=40, sheet_ohm=1, max_dc_ma=1) for k in layers[:4]],
                       via=[dict(layer=k, cut_dbu=10, ohm=1, max_dc_ma=1) for k in layers[4:]])
        materials = [dict(layer=k, material='synthetic', valid_min_c=0, valid_max_c=100,
                          alpha_per_c=.01) for k in layers]
        results = [dict(layer=k, material='synthetic', alpha_per_c=.01, reference_ohm=1,
                        effective_ohm=1.5) for k in layers]
        temps = dict(reference_c=25, operating_c=75, dc_limits_c=75, frequency_mhz=100)
        contacts = {}
        for role, net, y in [('supply', 'P', 20), ('return', 'G', 30)]:
            pad = dict(id=net, xy_dbu=[10, y], layer=[4, 0], contact_ohm=1,
                       package_ohm=resistance - 1, max_dc_ma=1)
            contacts[net] = [pad]
            source = dict(pad, current_ma=.5, contact_drop_mv=.5, package_drop_mv=.5 * (resistance - 1),
                          dissipation_uw=resistance / 4, limit_ma=1, utilization=.5)
            report[role].update(sources=[source], contact_violations=0, contact_and_package_uw=resistance / 4)
        profile['operating_point'] = dict(temps, materials=materials, contacts=contacts, activity={
            'U': dict(leakage_ua=100, internal_ua=100, load_ff=3000, rises_per_cycle=1)})
        report['source_model'] = 'series_contacts'
        report['operating_point'] = dict(temps, activity_instances=1, leakage_ma=.1, internal_ma=.1,
                                         switched_ma=.3, ideal_die_min_drop_mv=resistance,
                                         metal_per_square=results[:4], via_per_cut=results[4:])
        pin = save(self.power / 'profile.json', profile)
        report['files']['profile.json'] = pin
        report['binding']['profile_sha256'] = points['binding']['profile_sha256'] = pin
        report['files']['points.json'] = save(self.power / 'points.json', points)
        self.repin(report)

    def repin(self, report):
        pin = save(self.power / 'manifest.json', report)
        save(self.plan, dict(read(self.plan), power_manifest_sha256=pin))

    def test_series_contacts_bound_prevents_futile_widening(self):
        for resistance in (1, 41):
            self.prepare()
            self.series(resistance)
            self.out = self.root / str(resistance)
            r = self.execute()
            if resistance == 1:
                self.assertEqual(r['status'], 'CANDIDATE')
                self.assertEqual(read(self.out / 'baseline-profile.json'), read(self.power / 'profile.json'))
            else:
                self.assertEqual(r['status'], 'RECOMMEND_ONLY')
                self.assertIn('package loss', r['reason'])
                self.assertFalse((self.out / 'project').exists())

    def test_reject_inconsistent_contacts_activity_and_temperature(self):
        self.series(3)
        for key, value in [('operating_c', 20), ('switched_ma', .2), ('ideal_die_min_drop_mv', 10)]:
            report = read(self.power / 'manifest.json')
            original = report['operating_point'][key]
            report['operating_point'][key] = value
            self.repin(report)
            with self.assertRaises(ValueError):
                self.execute()
            report['operating_point'][key] = original
            self.repin(report)
        report['return']['sources'][0]['package_ohm'] = 1
        self.repin(report)
        with self.assertRaises(ValueError):
            self.execute()
        self.assertFalse(self.out.exists())

    def test_candidate_deltas_and_isolated_cli(self):
        r = subprocess.run([sys.executable, '-I', '-B', eco.__file__, self.db, self.plan, self.out],
                           stdout=subprocess.PIPE, check=True)
        report = read(self.out / 'manifest.json')
        self.assertEqual(json.loads(r.stdout), report)
        self.assertEqual(report['status'], 'CANDIDATE')
        self.assertEqual(report['candidate_checks'], 'NOT_RUN')
        self.assertIs(report['release_allowed'], False)
        self.assertEqual(report['policy_sha256'], eco.sha(self.plan.read_bytes()))
        old, new = self.db / 'r0/inputs', self.out / 'project'
        self.assertEqual(read(new / 'tech.json'), dict(read(old / 'tech.json'), ring=64))
        expected = read(old / 'project.json')
        expected['sha256']['tech.json'] = eco.sha((new / 'tech.json').read_bytes())
        self.assertEqual(read(new / 'project.json'), expected)
        self.assertEqual(report['candidate_sha256'], eco.sha((new / 'project.json').read_bytes()))
        self.assertEqual(report['project_sha256'], self.binding['project_sha256'])
        self.assertEqual((new / 'top.sdc').read_bytes(), b'clock')
        self.assertEqual((new / 'lib/cell.gds').read_bytes(), b'cell')
        self.assertEqual((self.out / 'baseline-profile.json').read_bytes(), (self.power / 'profile.json').read_bytes())
        with self.assertRaises(ValueError):
            self.execute()

    def test_no_candidate_outside_ir_only_scope(self):
        for i, (drop, em) in enumerate([(40, 0), (50, 1), (1000, 0), (5, 1), (50, 0)]):
            self.prepare(drop, em)
            self.out = self.root / str(i)
            if i == 4:
                save(self.plan, dict(read(self.plan), allowed_ring_dbu=[40, 41, 46, 72, 100]))
            result = self.execute()
            self.assertEqual(result['status'], 'RECOMMEND_ONLY')
            self.assertIsNone(result['candidate_project'])
            self.assertFalse((self.out / 'project').exists())

    def test_no_unapproved_changes(self):
        original = read(self.plan)
        for update in (dict(current_ua={'U': 1}), dict(allowed_ring_dbu=[True]),
                       dict(power_manifest_sha256='0' * 64), dict(sources_dbu={}), dict(max_drop_mv=80)):
            save(self.plan, dict(original, **update))
            with self.assertRaises(ValueError):
                self.execute()
            self.assertFalse(self.out.exists())

    def test_input_fingerprints(self):
        for folder, name in ((self.db, 'r0/constraints.sdc'), (self.db, 'r4/artifacts/layout.gds'),
                             (self.db, 'r1/manifest.json'), (self.power, 'points.json'),
                             (self.power, 'profile.json'), (self.db, 'r0/inputs/tech.json')):
            file = folder / name
            old = file.read_bytes()
            file.write_bytes(old + b' ')
            with self.assertRaises(ValueError):
                self.execute()
            self.assertFalse(self.out.exists())
            file.write_bytes(old)

    def test_reject_inconsistent_source_or_load_even_with_new_pin(self):
        for update in (dict(current_ua={'U': 1}), dict(sources_dbu={'P': [[0, 20]], 'G': [[10, 30]]})):
            old = self.profile
            self.profile = dict(old, **update)
            self.prepare()
            with self.assertRaises(ValueError):
                self.execute()
            self.profile = old

    def test_no_escape_and_no_writes_to_inputs(self):
        for location in (self.db / 'r0' / 'new', self.power / 'new'):
            with self.assertRaises(ValueError):
                eco.run(self.db, self.plan, location)
            self.assertFalse(location.exists())
        for name in ('../plan.json', 'r0/../../plan.json', 'r0\\inputs\\tech.json', 'x:stream'):
            with self.assertRaises(ValueError):
                eco.local(self.db, name, 4096)


if __name__ == '__main__':
    unittest.main()
