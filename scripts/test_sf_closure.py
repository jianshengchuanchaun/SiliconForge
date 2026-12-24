"""No PDK, license or external checks are used here."""
import unittest
if __package__:
    from .sf_signoff.closure import plan_checks,action,improves,SCHEMA
else:
    from sf_signoff.closure import plan_checks,action,improves,SCHEMA


class ClosureTests(unittest.TestCase):
    def setUp(self):
        self.plan=dict(schema=SCHEMA,project="example.json",profile="block/profile.json",profile_sha256="a"*64,
                       grid_dbu=5,offgrid_rule="GRID",supply_ports=[dict(instance="x",pin="VCC")])
        self.r=dict(checks_sha256="rules",drc_tool="v1",lvs_tool="v1",source_sha256="s",
                    deck_hashes={"drc":"d","lvs":"l"},drc_rules={"GRID":2,"NW":1},count=3,lvs="FAIL")
        self.grid=dict(self.r,drc_rules={"NW":1},count=1)
        self.ports=dict(self.grid,lvs="PASS")
        self.lvs="  1   ** missing port **         VCC on net: VCC\n"

    def test_grid_precedes_exact_port_promotion(self):
        self.assertEqual(action(self.plan,[],self.r,self.lvs),"align_grid")
        self.assertTrue(improves(self.plan,"align_grid",self.r,self.grid))
        self.assertEqual(action(self.plan,["align_grid"],self.grid,self.lvs),"promote_supplies")
        self.assertTrue(improves(self.plan,"promote_supplies",self.grid,self.ports))
        self.assertIsNone(action(self.plan,[],self.ports,self.lvs))

    def test_never_repeats_or_guesses(self):
        self.assertIsNone(action(self.plan,["align_grid"],self.r,self.lvs))
        self.assertIsNone(action(self.plan,["promote_supplies"],self.grid,self.lvs))
        for text in ["",self.lvs*2,self.lvs.replace("net: VCC","net: N"), self.lvs+"** missing port **"]:
            self.assertIsNone(action(self.plan,[],self.grid,text))

    def test_rejects_regression_and_changed_evidence(self):
        for key in ("checks_sha256","drc_tool","lvs_tool","deck_hashes","source_sha256"):
            self.assertFalse(improves(self.plan,"align_grid",self.r,dict(self.grid,**{key:"changed"})))
        self.assertFalse(improves(self.plan,"align_grid",self.r,dict(self.grid,drc_rules={"NEW":1})))
        self.assertFalse(improves(self.plan,"align_grid",dict(self.r,lvs="PASS"),self.grid))
        self.assertFalse(improves(self.plan,"promote_supplies",self.grid,self.grid))

    def test_requires_explicit_recipe(self):
        plan_checks(self.plan)
        for patch in (dict(command="bad"),dict(grid_dbu=True),dict(grid_dbu=0),dict(offgrid_rule="*"),
                      dict(supply_ports=self.plan["supply_ports"]*2),dict(supply_ports=[{"pin":"VCC"}])):
            with self.assertRaises(ValueError):
                plan_checks(dict(self.plan,**patch))
