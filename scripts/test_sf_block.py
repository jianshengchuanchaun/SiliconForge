"""Offline block preflight and execution-path tests with a public GDS and fake EDA reports."""
from contextlib import ExitStack, redirect_stdout
import io
import json
import os
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

if __package__:
    from .sf_signoff import bridge
    from .test_sf_flow import SyntheticKit, digest, jobs, reports
else:
    from sf_signoff import bridge
    from test_sf_flow import SyntheticKit, digest, jobs, reports

# Follow the worker's absolute imports even under package-based unittest.
flow = sys.modules[bridge.Run.__module__]
GDS = (Path(__file__).resolve().parents[1] / "examples" / "pair.gds").read_bytes()
CDL = b".SUBCKT TOP A B\nR0 A B 100\n.ENDS TOP\n"
MAP = b"PAD drawing 1 0\nWIRE drawing 2 7\n"
SCOPE = "hierarchical_block"
DEVICE_PATH = "decks/empty.cdl"
INCLUDE = b'.include "decks/empty.cdl"\n'
DEVICES = (b"* example device pins\n.subckt NM_TEST D G\n+ S B\n.ends NM_TEST\n"
           b".SUBCKT PM_TEST D G S B\n.ENDS\n")


class BlockTests(SyntheticKit):
    def setUp(self):
        super().setUp()
        self.config.update(schema="siliconforge.block.v1", scope=SCOPE, isolated_cell=False,
                           repair_layers=[], cell="TOP")
        self.asset("ref.gds", GDS)
        self.asset("ref.cdl", CDL)
        self.asset("layers.map", MAP)
        self.profile = self.read()
        self.expected_source = CDL
        self.cells = [dict(name="TOP", top=True, local_instances=2),
                      dict(name="PAD", top=False, local_instances=0)]
        self.layers = dict(used_pairs=2, covered_pairs=2, missing_count=0, ambiguous_pairs=0)
        use = ExitStack()
        self.addCleanup(use.close)
        use.enter_context(patch.dict(os.environ, {}, clear=True))
        use.enter_context(patch.object(flow.subprocess, "run", side_effect=AssertionError))
        self.cli = use.enter_context(patch.object(flow, "cli", side_effect=self.inspect))
        self.launch = use.enter_context(patch.object(flow, "launch", side_effect=self.fake_runner))

    def inspect(self, _exe, op, path, *args, stdin=b""):
        self.assertEqual(path.read_bytes(), GDS)
        if op == "inspect":
            return {"cells": self.cells, "dbu_m": 1e-9}
        self.assertEqual(op, "check-layers")
        self.assertEqual(args, ("-",))
        self.assertEqual(stdin, MAP)
        return self.layers

    def fake_runner(self, files, checks, host):
        self.assertEqual(files["input.gds"], GDS)
        self.assertEqual(files["source.cdl"], self.expected_source)
        self.assertIn("decks/shared.inc", files)
        self.assertEqual(checks, {kind: self.config[kind + "_deck"] for kind in checks})
        products = {name: data.replace(b"DEMO", b"TOP") for name, data in reports().items()
                    if name.split(".")[0] in checks}
        return jobs(), products

    def invoke(self, mode, *extra, data=GDS, **env):
        args = ["bridge.py", "--profile", str(self.manifest), "--mode", mode,
                "--cli", "offline", *map(str, extra)]
        out = io.StringIO()
        with io.TextIOWrapper(io.BytesIO(data)) as stdin, patch.object(sys, "stdin", stdin), \
                patch.object(sys, "argv", args), patch.dict(os.environ, env), redirect_stdout(out):
            bridge.main()
        return json.loads(out.getvalue())

    def test_preflight_shows_verified_block_scope_and_pins_without_launch(self):
        result = self.invoke("pdk", "--fingerprint", self.profile.fingerprint)
        self.assertEqual(result["scope"], SCOPE)
        self.assertEqual(result["layout_sha256"], digest(GDS))
        self.assertEqual(result["reference_sha256"], digest(GDS))
        self.assertEqual(result["source_sha256"], digest(CDL))
        self.assertEqual(result["deck_hashes"]["drc"], digest(b"test rules"))
        self.assertEqual((result["cells"], result["top_instances"], result["covered_pairs"]), (2, 2, 2))
        for key, value in self.layers.items():
            self.assertEqual(result[key], value)
        self.assertFalse(result["isolated_cell"] or result["repair_allowed"] or result["release_allowed"])
        self.assertTrue(result["lvs_ready"])
        self.assertNotIn(str(self.root), json.dumps(result))
        self.assertFalse((self.root / "runs").exists())
        self.launch.assert_not_called()

    def test_original_bytes_reach_executor_and_reports_are_bound_in_all_modes(self):
        for mode, host in (("both", None), ("drc", "test.invalid"), ("lvs", None)):
            args = ["--eda-host", host] if host else []
            result = self.invoke(mode, *args, SF_EXPECT_GDS_SHA256=digest(GDS),
                                 SF_EXPECT_SOURCE_SHA256=digest(CDL))
            self.assertEqual(self.launch.call_args.args[2], host)
            self.assertEqual(result["scope"], SCOPE)
            self.assertEqual(result["kit"]["scope"], SCOPE)
            self.assertEqual(result["input"]["scope"], SCOPE)
            self.assertEqual(result["layout_sha256"], digest(GDS))
            self.assertEqual(result["checked"]["layout_sha256"], digest(GDS))
            self.assertEqual(result["source_sha256"], digest(CDL))
            self.assertEqual(result["outcome"], "CHECKED")
            self.assertEqual(result["human_approval"], "PENDING")
            self.assertFalse(result["release_allowed"] or result["repair_accepted"])
            for kind in ("drc", "lvs"):
                expected = "PASS" if mode in ("both", kind) else "NOT_RUN"
                self.assertEqual(result["checked"][kind]["status"], expected)
            path = self.root / "runs" / result["run_id"]
            self.assertEqual((path / "input.gds").read_bytes(), GDS)
            self.assertEqual(json.loads((path / "result.json").read_bytes()), result)
            self.assertFalse((path / "normalized.gds").exists())
        self.assertEqual(self.launch.call_count, 3)

    def test_byte_changes_overrides_and_repair_are_blocked_before_a_job(self):
        # Even a timestamp-only change to a valid stream invalidates the pin.
        edited = bytearray(GDS)
        edited[13] ^= 1
        for mode, extra, kwargs in [
            ("drc", [], dict(data=bytes(edited))),
            ("both", [], dict(data=b"")),
            ("lvs", [], dict(SF_EXPECT_SOURCE_SHA256="0"*64)),
            ("drc", [], dict(SF_EXPECT_GDS_SHA256="0"*64)),
            ("repair", [], {}),
            ("both", ["--fingerprint", "0"*64], {}),
            ("lvs", ["--source", self.root / "ref.cdl"], {}),
        ]:
            with self.subTest(mode=mode, args=extra), self.assertRaises(ValueError):
                self.invoke(mode, *extra, **kwargs)
        self.assertFalse((self.root / "runs").exists())
        self.cli.assert_not_called()
        self.launch.assert_not_called()
        with self.assertRaises(ValueError):
            self.profile.inputs(bytes(edited))
        for data, mode in [(GDS, "repair"), (bytes(edited), "both")]:
            result = bridge.Run("offline", self.profile, None).run(data, mode)
            self.assertEqual(result["outcome"], "BLOCKED")
            self.assertNotIn("checked", result)
        self.launch.assert_not_called()

    def test_block_has_exact_scope_no_repair_and_one_flat_cdl_definition(self):
        for change in (dict(isolated_cell=True), dict(isolated_cell=0),
                       dict(scope="full_chip"), dict(repair_layers=[[1, 0]]),
                       dict(release_allowed=True), dict(schema="siliconforge.pdk.v1")):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.read(**change)
        for bad in (CDL + CDL, CDL + b".SUBCKT PAD A\n.ENDS\n", CDL.replace(b"TOP", b"OTHER"),
                    CDL + b".include child.spi\n", CDL + b"\0"):
            self.asset("ref.cdl", bad)
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                self.read()
        self.launch.assert_not_called()

    def test_requires_matching_unique_nonleaf_top_and_mapped_layers(self):
        top, child = self.cells
        for cells in ([], [top], [top, dict(child, top=True)], [dict(top, name="OTHER"), child],
                      [dict(top, local_instances=0), child], [dict(top, top=False), child]):
            self.cells = cells
            with self.subTest(cells=cells), self.assertRaises(ValueError):
                self.invoke("pdk")
        self.cells = [top, child]
        for field in ("missing_count", "ambiguous_pairs"):
            with patch.dict(self.layers, {field: 1}), self.assertRaises(ValueError):
                self.invoke("pdk")
        self.launch.assert_not_called()

    def test_only_pinned_empty_device_declarations_reach_the_executor(self):
        self.expected_source = INCLUDE + CDL
        self.asset("ref.cdl", self.expected_source)
        with self.assertRaises(ValueError):
            self.read()
        self.asset(DEVICE_PATH, DEVICES)
        self.read()
        result = self.invoke("lvs")
        self.assertEqual(result["source_sha256"], digest(self.expected_source))
        self.assertEqual(result["checked"]["lvs"]["status"], "PASS")
        self.assertEqual(self.launch.call_args.args[0][DEVICE_PATH], DEVICES)
        (self.root / DEVICE_PATH).write_bytes(DEVICES + b"* changed")
        with self.assertRaises(ValueError):
            self.invoke("lvs")
        self.assertEqual(self.launch.call_count, 1)

    def test_rejects_nonempty_devices_nested_includes_and_unapproved_paths(self):
        self.asset("ref.cdl", INCLUDE + CDL)
        for bad in (b"* nothing\n", b".subckt N D G\n", b".subckt N D G\n.ends M\n",
                    DEVICES + INCLUDE, DEVICES + DEVICES, DEVICES + CDL,
                    b".subckt N D G\nR1 D G 100\n.ends N\n",
                    b".subckt N D G\n+ .include bad\n.ends N\n",
                    b".subckt N D G\n.lib other\n.ends N\n", DEVICES + b"\x00"):
            self.asset(DEVICE_PATH, bad)
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                self.read()
        self.asset(DEVICE_PATH, DEVICES)
        self.asset("decks/second.cdl", DEVICES)
        for directive in (INCLUDE + INCLUDE, INCLUDE + b"+ extra\n", b'.inc "decks/empty.cdl"\n',
                          b'.include "decks/second.cdl"\n', b'.include "../decks/empty.cdl"\n',
                          b'.include "decks/empty.cdl" extra\n', b".hdl arbitrary\n"):
            self.asset("ref.cdl", directive + CDL)
            with self.subTest(directive=directive), self.assertRaises(ValueError):
                self.read()
        self.launch.assert_not_called()

    def test_refuses_mutation_between_inspection_and_submission(self):
        def changed(*args, **kwargs):
            result = self.inspect(*args, **kwargs)
            if args[1] == "check-layers":
                args[2].write_bytes(b"replaced during check")
            return result

        self.cli.side_effect = changed
        result = self.invoke("both")
        self.assertEqual(result["outcome"], "BLOCKED")
        self.assertNotIn("checked", result)
        self.launch.assert_not_called()

    def test_legacy_isolated_profile_still_rejects_a_hierarchy(self):
        self.config.pop("scope")
        self.read(schema="siliconforge.pdk.v1", isolated_cell=True)
        with self.assertRaisesRegex(ValueError, "isolated"):
            self.invoke("pdk")
        self.launch.assert_not_called()


if __name__ == "__main__":
    unittest.main()
