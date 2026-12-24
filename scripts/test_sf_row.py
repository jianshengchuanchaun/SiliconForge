"""Exercise decision-making without a process library or license."""
import unittest

if __package__:
    from .sf_signoff.row_flow import SCHEMA, action, clean, density_retry, improves, validate
else:
    from sf_signoff.row_flow import SCHEMA, action, clean, density_retry, improves, validate


class RowTests(unittest.TestCase):
    def setUp(self):
        self.p = dict(schema=SCHEMA, profile="ref/profile.json",profile_sha256="a"*64,
                      library="cells.gds",well_rules=["WELL"],path_rules=["PATH"],
                      density_rules=["D1","D2"],tap=dict(master="T",offset=0,pitch=1000),
                      density=[{}],row=dict(schema="siliconforge.row.v1",
                      cells=[dict(x=20)],fillers=["F"],rails=[dict(check_masters=True)]))
        self.base = dict(drc="FAIL",lvs="FAIL",erc="FAIL",count=4,drc_rules={"WELL":3,"D1":1},
                         layout_sha256="g0",erc_rules={"PATH":2},erc_count=2,lvs_count=1,
                         drc_checks=10,erc_checks=1,source_sha256="s",deck_hashes={"drc":"d","lvs":"l"},
                         checks_sha256="checks",erc_checks_sha256="erc",drc_tool="v",lvs_tool="v")
        self.tap = dict(self.base,layout_sha256="g1",lvs="PASS",erc="PASS",erc_count=0,lvs_count=0,
                        erc_rules={"PATH":0},count=1,drc_rules={"D1":1})
        self.last = dict(self.tap,layout_sha256="g2",drc="PASS",count=0,drc_rules={})

    def test_reports_drive_each_step(self):
        validate(self.p)
        self.assertEqual(action(self.p,[],self.base),"tap")
        self.assertTrue(improves(self.base,self.tap,"tap"))
        self.assertEqual(action(self.p,["tap"],self.tap),"density")
        self.assertTrue(improves(self.tap,self.last,"density"))
        self.assertTrue(clean(self.last))
        self.assertFalse(clean(dict(self.last,erc="UNKNOWN")))
        self.assertIsNone(action(self.p,["tap","density"],self.last))

    def test_new_density_is_rejected_and_only_a_combined_retry_is_possible(self):
        new=dict(self.tap,drc_rules={"D1":1,"D2":1},count=2)
        self.assertFalse(improves(self.base,new,"tap"))
        self.assertTrue(density_retry(self.p,self.base,new))
        for change in [dict(drc_rules={"SHORT":1}),dict(erc="UNKNOWN"),dict(erc_count=1),
                       dict(checks_sha256="changed"),dict(lvs="FAIL"),dict(count=6)]:
            self.assertFalse(density_retry(self.p,self.base,dict(new,**change)))
        self.assertTrue(improves(self.base,self.last,"density"))

    def test_no_guesses_or_scope_changes(self):
        for change in [dict(erc="UNKNOWN"),dict(erc_rules={"OTHER":1}),dict(erc_rules={}),
                       dict(drc_rules={"WELL":1,"OTHER":1}),dict(lvs="NOT_RUN")]:
            self.assertIsNone(action(self.p,[],dict(self.base,**change)))
        for key in ["drc_tool","lvs_tool","erc_checks","drc_checks","checks_sha256",
                    "erc_checks_sha256","source_sha256","deck_hashes"]:
            self.assertFalse(improves(self.tap,dict(self.last,**{key:None}),"density"))
        self.assertIsNone(action(self.p,["tap"],self.base))
        self.assertIsNone(action(self.p,["density"],self.tap))

    def test_reject_ambiguous_or_unbound_plan(self):
        for patch in [dict(host="remote"),dict(well_rules=["D1"]),dict(path_rules=[]),
                      dict(row=dict(self.p["row"],cells=[{}])),dict(row=dict(self.p["row"],rails=[{}]))]:
            with self.assertRaises(ValueError):
                validate(dict(self.p,**patch))
