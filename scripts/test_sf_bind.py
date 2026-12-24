"""Offline binding tests. No process kit, network or installed EDA tool is used."""
from contextlib import ExitStack, redirect_stderr, redirect_stdout
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

if __package__:
    from .sf_signoff import bind
else:
    from sf_signoff import bind

chip = bind.chip
LAYERS = (b"# SYNTHETIC\nM1 drawing 1 0\nM1 drawing 1 0\nM2 drawing 2 0\n"
          b"M2 purpose 2 0 ; legacy\nM3 drawing 3 0\nM3 other 3 0\nM4 drawing 4 0\n")
SOURCE = b".subckt CHIP A B\n.ends CHIP\n"


class BindingTests(unittest.TestCase):
    def setUp(self):
        use = ExitStack()
        self.addCleanup(use.close)
        self.root = Path(use.enter_context(tempfile.TemporaryDirectory())).resolve()
        use.enter_context(patch.dict(os.environ, {}, clear=True))
        use.enter_context(patch.object(chip, "cli", side_effect=self.inspector))
        use.enter_context(patch.object(chip.subprocess, "run", side_effect=AssertionError))
        self.run_job = use.enter_context(patch.object(chip.Chip, "run", side_effect=AssertionError))
        self.template = self.root / "kit" / "profile.json"
        self.template.parent.mkdir()
        self.layout = self.root / "changed.gds"
        self.layout.write_bytes(b"new")
        self.output = self.root / "copy"
        self.source = self.root / "selected.cdl"
        self.source.write_bytes(SOURCE)
        self.assets = {"old.gds": b"old", "demo.map": LAYERS, "prior.cdl": b"* old\n" + SOURCE}
        for name, data in self.assets.items():
            (self.template.parent / name).write_bytes(data)
        self.profile = dict(schema=chip.SCHEMA, cell="CHIP", kit="synthetic", stack="STACK",
                            stack_confirmed=False, release_allowed=False, layout="old.gds",
                            layermap="demo.map", source="prior.cdl", human_approval="APPROVED",
                            runner_sha256=chip.digest(b"test runner"),
                            deck_hashes={"drc": chip.digest(b"test drc")},
                            deck_versions={"drc": "A", "lvs": "B"},
                            asset_hashes={k: chip.digest(v) for k, v in self.assets.items()})
        self.save()
        self.used = {b"old": [[1, 0], [2, 0], [11, 7]], b"new": [[2, 0], [11, 7], [4, 0]]}
        self.new_dbu = 1e-9
        self.new_top = "CHIP"
        self.truncate = False

    def save(self, **changes):
        self.template.write_text(json.dumps({**self.profile, **changes}), encoding="utf8")

    def inspector(self, _, command, layout, *args):
        design = layout.read_bytes()
        used = self.used[design]
        if command == "inspect":
            return {"cells": [{"top": True, "name": self.new_top if design == b"new" else "CHIP"}],
                    "dbu_m": self.new_dbu if design == b"new" else 1e-9, "layers": used}
        self.assertEqual(command, "check-layers")
        self.assertEqual(args[0].read_bytes(), LAYERS)
        missing = [pair for pair in used if pair[0] > 4]
        return dict(used_pairs=len(used), covered_pairs=len(used) - len(missing),
                    ambiguous_pairs=sum(pair[0] in (2, 3) for pair in used),
                    missing_count=len(missing), missing_pairs=[] if self.truncate else missing)

    def invoke(self, *extra, success=False):
        args = ["--cli", "offline", "--layout", str(self.layout), "--template", str(self.template),
                "--output", str(self.output), *map(str, extra)]
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            code = bind.main(args)
        self.run_job.assert_not_called()
        self.assertFalse(list(self.root.glob(".sf-bind-*")))
        if success:
            self.assertEqual(code, 0, err.getvalue())
            self.assertEqual(err.getvalue(), "")
            return json.loads(out.getvalue())
        self.assertNotEqual(code, 0)
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(len(err.getvalue().splitlines()), 1)
        self.assertNotIn(str(self.root), err.getvalue())
        self.assertNotIn("PRIVATE", err.getvalue())
        self.assertFalse(self.output.exists())
        return err.getvalue()

    def test_copy_retains_old_mapping_warning_but_drops_prior_netlist_and_approval(self):
        old_hash = chip.hash_file(self.template)
        info = self.invoke("--fingerprint", old_hash, "--expected-layout", chip.hash_file(self.layout),
                           success=True)
        self.assertEqual(info["reference_sha256"], chip.digest(b"new"))
        self.assertEqual(info["profile_sha256"], chip.hash_file(self.output / "profile.json"))
        self.assertFalse(info["stack_confirmed"] or info["release_allowed"] or info["lvs_ready"])
        self.assertIsNone(info["source_sha256"])
        self.assertEqual(info["missing_pairs"], [[11, 7]])
        self.assertEqual(info["ambiguous_pairs"], 1)
        self.assertTrue(info["warnings"])
        self.assertEqual({p.name for p in self.output.iterdir()},
                         {"layout.gds", "layers.layermap", "profile.json"})
        path = self.output / "profile.json"
        published = chip.Chip(path, path.read_bytes(), "offline")
        self.assertNotIn("human_approval", published.p)
        self.assertNotIn("source", published.p)
        self.assertEqual(published.p["deck_hashes"], self.profile["deck_hashes"])
        self.assertEqual(published.info["profile_sha256"], info["profile_sha256"])
        self.assertEqual(chip.hash_file(self.template), old_hash)
        self.assertEqual(self.layout.read_bytes(), b"new")
        for name, data in self.assets.items():
            self.assertEqual((self.template.parent / name).read_bytes(), data)

    def test_explicit_source_requires_lvs_digest_and_self_contained_matching_netlist(self):
        self.invoke("--source", self.source)
        self.profile["deck_hashes"]["lvs"] = chip.digest(b"test lvs")
        self.save()
        for value in (b".subckt OTHER A B\n", SOURCE + SOURCE, SOURCE + b".include PRIVATE\n"):
            self.source.write_bytes(value)
            self.invoke("--source", self.source)
        self.source.write_bytes(SOURCE)
        self.used[b"new"] = [[4, 0]]
        info = self.invoke("--source", self.source, success=True)
        self.assertEqual(info["source_sha256"], chip.digest(SOURCE))
        self.assertEqual((self.output / "source.cdl").read_bytes(), SOURCE)
        self.assertTrue(info["lvs_ready"])
        self.assertNotIn("warnings", info)

    def test_equally_many_but_different_unresolved_pairs_are_blocked(self):
        self.used[b"new"] = [[2, 0], [12, 7]]
        self.assertIn("unmapped", self.invoke())
        self.used[b"new"] = [[3, 0], [11, 7]]
        self.assertIn("ambiguous", self.invoke())
        self.truncate = True
        self.assertIn("Incomplete", self.invoke())

    def test_rejects_mismatched_top_units_and_file_hashes(self):
        self.invoke("--fingerprint", "0" * 64)
        self.invoke("--expected-layout", "0" * 64)
        self.new_top = "PRIVATE"
        self.invoke()
        self.new_top = "CHIP"
        self.new_dbu = 2e-9
        self.invoke()
        self.new_dbu = 1e-9
        for name, data in self.assets.items():
            path = self.template.parent / name
            path.write_bytes(data + b"PRIVATE")
            self.invoke()
            path.write_bytes(data)

    def test_rejects_invalid_template_pins_and_does_not_echo_private_data(self):
        for changes in (dict(runner_sha256="PRIVATE"), dict(release_allowed=True),
                        dict(deck_hashes={}), dict(deck_hashes={"drc": "z"*64}),
                        dict(deck_versions={"drc": "", "lvs": "B"}), dict(layermap="../PRIVATE")):
            self.save(**changes)
            self.invoke()
        self.template.write_bytes(b'{"PRIVATE":bad}')
        self.invoke()

    def test_demo_build_and_stale_receipt_are_rejected(self):
        manifest = self.root / "build.json"
        data = dict(schema="siliconforge.build.v1", stage="streamed", top="CHIP",
                    layout_sha256=chip.hash_file(self.layout), release_allowed=False)
        for purpose in ("demo", "unknown"):
            manifest.write_text(json.dumps(dict(data, purpose=purpose)))
            self.invoke()
        manifest.write_text(json.dumps(dict(data, purpose="physical", layout_sha256="0"*64)))
        self.invoke()
        manifest.write_text(json.dumps(dict(data, purpose="physical")))
        self.invoke(success=True)

    def test_input_or_staged_mutation_before_publish_is_rejected(self):
        for which in ("layout", "staging", "template"):
            def mutate(old, new, *_):
                path = {"layout": self.layout, "staging": new.root / "layout.gds",
                        "template": self.template}[which]
                path.write_bytes(b"changed")
            with patch.object(bind, "check_coverage", side_effect=mutate):
                self.assertIn("changed", self.invoke())
            self.layout.write_bytes(b"new")
            self.save()

    def test_never_overwrites_an_existing_directory(self):
        self.output.mkdir()
        original = self.output / "profile.json"
        original.write_bytes(b"keep")
        with self.assertRaises(bind.BindingError):
            bind.bind("offline", self.layout, self.template, self.output)
        self.assertEqual(original.read_bytes(), b"keep")


if __name__ == "__main__":
    unittest.main()
