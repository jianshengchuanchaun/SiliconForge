"""Offline marker sampling tests. No remote connection or private data."""
import ast
import io
import json
import os
from pathlib import Path
import shlex
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

if __package__:
    from .sf_signoff import sample as s
    from .test_sf_compare import EDGES, SQUARE, TRIANGLE, fixture, write
else:
    from sf_signoff import sample as s
    from test_sf_compare import EDGES, SQUARE, TRIANGLE, fixture, write


RDB = (b"TOP 1000\nMETA\n0 0 1\nprivate deck notes\n"
       b"S\n1 1 0 time\ne 1 2\n-1 -1 0 20\n10 2 11 7\n"
       b"W\n2 2 1 time\nproprietary description\n"
       b"p 1 4\nCN TOP c 1 0 0 1 0 0 0\n0 0\n20 0\n20 20\n0 20\n"
       b"p 2 3\n0 0\n20 0\n20 20\n")
EXPECTED = ("TOP 1000\nS\n1 1 0\n" + EDGES + "W\n1 1 0\n" + SQUARE).encode()
HOST = "test@eda.invalid"


def tiny_scan(stream, names):
    """Only used to stand in for Linux grep with tiny test files."""
    result = {}
    stream.seek(0)
    while True:
        offset = stream.tell()
        row = stream.readline()
        if not row:
            return result
        name = row.rstrip(b"\r\n").decode("ascii")
        if name in names:
            if name in result:
                raise ValueError("duplicate")
            result[name] = offset


def synthetic(root):
    run = fixture(root / "sf-sample", {"W": [SQUARE, TRIANGLE], "S": [EDGES]}, remote_only=True)
    checked = run / "checked"
    remote = root / s.chip.HOME / "runs" / (run.name + "-drc")
    remote.mkdir(parents=True)
    source = remote / "drc.results"
    source.write_bytes(RDB)
    job = checked / "drc.job.json"
    transfers = checked / "drc.artifacts.json"
    receipt, manifest = s.compare._json(job), s.compare._json(transfers)
    receipt["report_sha256"]["drc.results"] = s.digest(RDB)
    receipt["bytes"]["drc.results"] = len(RDB)
    write(job, receipt)
    manifest["drc.results"].update(sha256=s.digest(RDB), bytes=len(RDB))
    manifest["job.json"].update(sha256=s.chip.hash_file(job), bytes=job.stat().st_size)
    write(transfers, manifest)
    for path in (run / "result.json", checked / "evidence.json"):
        doc = s.compare._json(path)
        stage = doc.get("checked", doc)
        stage["drc"]["remote_run"] = remote.relative_to(root).as_posix()
        for file in (job, transfers):
            stage["report_sha256"][file.name] = s.chip.hash_file(file)
        write(path, doc)
    return run, source


class SampleTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name).resolve()
        self.run_dir, self.source = synthetic(self.home)
        self.preview = self.run_dir / "preview"
        self.index, self.job = s._request(self.run_dir, 1)
        # External processes are forbidden, including on negative paths.
        guard = patch.object(s.subprocess, "run", side_effect=AssertionError("unexpected command"))
        self.process = guard.start()
        self.addCleanup(guard.stop)

    def fetch(self, host, job):
        self.assertEqual(host, HOST)
        return s._read_source(self.source, job, tiny_scan)

    def test_index_pins_original_evidence_and_first_markers_in_source_order(self):
        original = {p: p.read_bytes() for p in self.run_dir.rglob("*") if p.is_file()}
        with patch.object(s, "_fetch", side_effect=self.fetch):
            result = s.sample(self.run_dir, HOST, 1)
        expected = dict(schema="siliconforge.drc-sample.v1", run_id=self.run_dir.name, cell="TOP",
                        result_sha256=s.chip.hash_file(self.run_dir / "result.json"),
                        summary_sha256=s.chip.hash_file(self.run_dir / "checked/drc.summary"),
                        layout_sha256=s.chip.hash_file(self.run_dir / "input.gds"),
                        source_sha256=s.digest(RDB), sample_sha256=s.digest(EXPECTED),
                        source_count=3, sample_count=2, per_rule=1, release_allowed=False)
        self.assertEqual(result, expected)
        self.assertEqual(s.compare._json(self.preview / "index.json"), expected)
        self.assertEqual((self.preview / "sample.rdb").read_bytes(), EXPECTED)
        self.assertEqual(self.source.read_bytes(), RDB)
        self.assertFalse((self.run_dir / "checked/drc.results").exists())
        for path, data in original.items():
            self.assertEqual(path.read_bytes(), data)
        with self.assertRaisesRegex(ValueError, "already exists"):
            s.sample(self.run_dir, HOST, 1)
        self.process.assert_not_called()

    def test_per_rule_is_a_ceiling_and_only_prefix_records_are_decoded(self):
        _, job = s._request(self.run_dir, 32)
        data = self.fetch(HOST, job)
        self.assertIn(b"W\n2 2 0\np 1 4", data)
        self.assertTrue(data.endswith(b"p 2 3\n0 0\n20 0\n20 20\n"))
        self.assertNotIn(b"private", data)
        self.assertEqual(s._extract(io.BytesIO(data), job), data)
        # With N=1 the second record need not be parsed. Every byte remains hashed.
        raw = RDB.replace(b"p 2 3", b"x 2 3")
        self.source.write_bytes(raw)
        with self.assertRaisesRegex(ValueError, "digest"):
            self.fetch(HOST, self.job)
        self.assertEqual(self.fetch(HOST, dict(self.job, source_sha256=s.digest(raw))), EXPECTED)

    def test_invalid_source_and_unusable_transforms_are_rejected(self):
        for raw in (RDB.replace(b"TOP 1000", b"WRONG 1000"),
                    RDB.replace(b"TOP 1000", b"TOP 0"),
                    RDB.replace(b"2 2 1", b"1 2 1"),
                    RDB.replace(b"e 1 2", b"e 2 2"),
                    RDB.replace(b"CN TOP", b"CN CHILD"),
                    RDB.replace(b"1 0 0 0\n", b"1 0 0 7\n"),
                    RDB.replace(b"p 1 4", b"p 1 2"),
                    RDB.replace(b"-1 -1", b"9007199254740992 -1"),
                    RDB.replace(b"-1 -1", b"+1 -1"),
                    RDB.split(b"p 1 4")[0], RDB + b"W\n"):
            self.source.write_bytes(raw)
            with self.subTest(raw=raw[:30]), self.assertRaises(ValueError):
                self.fetch(HOST, dict(self.job, source_sha256=s.digest(raw), bytes=len(raw)))

    def test_worker_protocol_grep_arguments_and_crlf_offsets_without_ssh(self):
        raw = RDB.replace(b"\n", b"\r\n")
        self.source.write_bytes(raw)
        job = dict(self.job, source_sha256=s.digest(raw), bytes=len(raw))
        worker = s._worker_source()
        ast.parse(worker, feature_version=(3, 8))

        def simulate(cmd, input, **kwargs):
            if cmd[0] == "/usr/bin/grep":
                self.assertEqual(kwargs["env"]["LC_ALL"], "C")
                self.assertEqual(cmd[1:5], ["-a", "-b", "-x", "-F"])
                self.assertIn(b"W\r\n", input)
                self.assertEqual(cmd[-1], "/proc/self/fd/" + str(kwargs["pass_fds"][0]))
                offsets = tiny_scan(io.BytesIO(raw), job["rules"])
                out = b"".join(f"{offset}:{name}\r\n".encode() for name, offset in offsets.items())
                return SimpleNamespace(returncode=0, stdout=out)
            self.assertEqual(cmd[0], "ssh")
            self.assertIn("StrictHostKeyChecking=yes", cmd)
            self.assertEqual(cmd[-2], HOST)
            self.assertIn("/usr/bin/python3 -I -B -c", cmd[-1])
            self.assertNotIn(self.run_dir.name, cmd[-1])
            self.assertEqual(json.loads(input), job)
            stdin, stdout = SimpleNamespace(buffer=io.BytesIO(input)), SimpleNamespace(buffer=io.BytesIO())
            with patch.object(os.path, "expanduser", return_value=str(self.home)), \
                    patch.object(sys, "stdin", stdin), patch.object(sys, "stdout", stdout):
                exec(shlex.split(cmd[-1])[-1], {})
            return SimpleNamespace(returncode=0, stdout=stdout.buffer.getvalue())

        self.process.side_effect = simulate
        self.assertEqual(s._fetch(HOST, job), EXPECTED)
        self.assertEqual(self.process.call_count, 2)

    def test_refuses_local_results_missing_pins_and_invalid_run_before_fetch(self):
        other = fixture(self.home / "sf-local", {"W": [SQUARE]})
        for limit in (0, -1, True, 1.5, 2**64):
            with self.assertRaises(ValueError):
                s.sample(self.run_dir, HOST, limit)
        with self.assertRaises(ValueError):
            s.sample(other, HOST)
        for name in ("input.gds", "checked/drc.artifacts.json", "checked/drc.job.json",
                     "checked/drc.summary"):
            path = self.run_dir / name
            data = path.read_bytes()
            path.write_bytes(data + b" ")
            with self.subTest(name=name), self.assertRaises(ValueError):
                s.sample(self.run_dir, HOST)
            path.write_bytes(data)
        with self.assertRaises(ValueError):
            s.sample(self.run_dir, "--invalid-host")
        for path in (self.run_dir / "result.json", self.run_dir / "checked/evidence.json"):
            value = s.compare._json(path)
            value.get("checked", value)["drc"]["remote_run"] = "elsewhere/sf-sample-drc"
            write(path, value)
        with self.assertRaisesRegex(ValueError, "Unexpected remote DRC run"):
            s.sample(self.run_dir, HOST)
        self.process.assert_not_called()
        self.assertFalse(self.preview.exists())

    def test_rechecks_local_pins_and_sample_before_publishing(self):
        for altered in (EXPECTED[:-6], EXPECTED.replace(b"W\n", b"S\n"),
                        EXPECTED.replace(b"e 1 2", b"e 1 0"), EXPECTED + b"extra\n"):
            with patch.object(s, "_fetch", return_value=altered), self.assertRaises(ValueError):
                s.sample(self.run_dir, HOST, 1)
        def stale(host, job):
            (self.run_dir / "input.gds").write_bytes(b"changed")
            return self.fetch(host, job)
        with patch.object(s, "_fetch", side_effect=stale), self.assertRaises(ValueError):
            s.sample(self.run_dir, HOST, 1)
        self.assertFalse(self.preview.exists())

    def test_refuses_source_change_after_hashing(self):
        def mutate(stream, rules):
            offsets = tiny_scan(stream, rules)
            with self.source.open("ab") as f:
                f.write(b"changed\n")
            return offsets
        with self.assertRaisesRegex(ValueError, "changed_source"):
            s._read_source(self.source, self.job, mutate)


if __name__ == "__main__":
    unittest.main()
