"""Real-valued gates, graph binding and separation between modes and corners."""
import copy
import json
from pathlib import Path
import tempfile
import unittest

from sf_signoff import portfolio as p


def candidate():
    q = dict(hold_ps=100., setup_ns=1.8, endpoints=42, target_met=True, status="PASS",
             hold_violations=0, setup_violations=0, clamped_lookups=0, max_cap_violations=0,
             max_slew_violations=0, hold_below_target=0, setup_below_target=0)
    scenes = [dict(q, mode=m, corner=c) for m in ("functional", "stress") for c in ("ss", "ff")]
    m = dict(hold_ps=100., setup_ns=1.8, mode_count=2, corner_count=2, scenario_count=4,
             sta="PASS", target_met=True, scenarios=scenes)
    return dict(mcmm=m, area=dict(growth_pct=1., within_budget=True), cap_ff=1000.)


class Portfolio(unittest.TestCase):
    def test_both_area_budgets_exact(self):
        db = dict(die=[-2, -2, 98, 98], active_area_dbu2=10**12)
        after = dict(die=[0, 0, 100, 101], active_area_dbu2=101*10**10)
        self.assertTrue(p.areas(db, after)["within_budget"])
        after["active_area_dbu2"] += 1
        self.assertFalse(p.areas(db, after)["within_budget"])
        self.assertFalse(p.areas(db, dict(db, die=[0, 0, 101, 101]))["within_budget"])
        for value in [0, -2, float("nan"), True]:
            with self.assertRaises(ValueError):
                p.areas(db, dict(db, active_area_dbu2=value))

    def test_every_timing_constraint(self):
        r = candidate()
        self.assertTrue(p.qualify(r, 100.))
        for edit in (dict(hold_ps=99.99999), dict(setup_ns=1.7999999), dict(target_met=False),
                     dict(mode="functional"), dict(corner="ss"), dict(max_slew_violations=1),
                     dict(status="UNKNOWN"), dict(endpoints=0), dict(hold_below_target=1)):
            row = copy.deepcopy(r)
            row["mcmm"]["scenarios"][-1].update(edit)
            self.assertFalse(p.qualify(row, 100.), str(edit))
        r["mcmm"]["scenarios"].clear()
        self.assertFalse(p.qualify(r, 100.))

    def test_rank_only_qualified_by_minima(self):
        a, b, c = [dict(candidate(), id=i, target_met=True) for i in "abc"]
        c["area"]["growth_pct"] = .2
        self.assertEqual(p.leaderboard([a, b, c]), ["c", "a", "b"])
        b["mcmm"]["hold_ps"] = 103.
        a["mcmm"]["setup_ns"] = 2.
        self.assertEqual(p.leaderboard([a, b, c]), ["b", "a", "c"])
        b["target_met"] = False
        self.assertEqual(p.leaderboard([a, b, c]), ["a", "c"])

    def test_never_downgrade_thresholds(self):
        plan = dict(policy=p.POLICY, setup_min_ns=1.8, max_area_pct=1.,
                    candidates=[dict(strategy=s) for s in p.STRATEGIES])
        self.assertTrue(p.enabled(plan))
        for change in (dict(policy=None), dict(setup_min_ns=1.7999), dict(max_area_pct=1.01)):
            with self.assertRaises(ValueError):
                p.enabled(dict(plan, **change))

    def test_no_logic_rewire_for_gate_sizing(self):
        def write(t, master, pin):
            d = t/"db/r4/artifacts"
            d.mkdir(exist_ok=True, parents=True)
            inst = dict(name="inv0", master=master, input=pin)
            (d/"synth.json").write_text(json.dumps(dict(mapped_sha256=master, instances=[inst])))
            return dict(top="toy", mapped_sha256=master, layout_sha256=master)
        with tempfile.TemporaryDirectory() as tmp:
            src, dest = Path(tmp)/"source", Path(tmp)/"trial"
            base, modified = write(src, "x4", "a"), write(dest, "x2", "a")
            item = dict(strategy="gate_sizing", resize=[{"instance": "inv0", "from": "x4", "to": "x2"}])
            p.mapping(src, dest, item, base, modified)
            with self.assertRaises(ValueError):
                p.mapping(src, dest, item, base, write(dest, "x2", "b"))


if __name__ == "__main__":
    unittest.main()
