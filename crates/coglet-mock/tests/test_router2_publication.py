"""Component controls for the diagnostic bridge and exact-report accounting.

The Unix echo here is explicitly a bridge unit fixture, never R3/publication
qualification; real acquisition/listeners/native oracles run in the opt-in lane.
"""
import importlib.util
import io
import json
from pathlib import Path
import socket
import struct
import tempfile
import threading
import tomllib
import unittest

HERE = Path(__file__).resolve().parents[1]

def load(name):
    spec = importlib.util.spec_from_file_location(name, HERE / f"{name}.py")
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module

peer = load("router2_operator_peer")
runner = load("run_router2_publication")
probe = load("router2_publication_probe")


class OperatorBridgeTests(unittest.TestCase):
    def test_exact_forwarding_and_post_eof_signal(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = root / "operator.sock"
            request = {"version": "local-1", "operation_id": "ab" * 16,
                       "op": "deploy", "params": {"source_tree": "cd" * 32}}
            reply = {"operation_id": request["operation_id"], "receipt": {"state": "applied"}}
            received = []
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as server:
                server.bind(str(path))
                server.listen(1)
                def serve():
                    with server.accept()[0] as connection, connection.makefile("rb") as incoming:
                        size = struct.unpack(">I", peer.read_exact(incoming, 4))[0]
                        received.append(json.loads(peer.read_exact(incoming, size)))
                        raw = json.dumps(reply).encode()
                        connection.sendall(struct.pack(">I", len(raw)) + raw)
                thread = threading.Thread(target=serve, daemon=True)
                thread.start()
                raw = peer.encode(request)
                output = io.BytesIO()
                peer.bridge(io.BytesIO(struct.pack(">I", len(raw)) + raw), output, path, root)
                thread.join(timeout=2)
                self.assertFalse(thread.is_alive())
            self.assertEqual(received, [request])
            data = output.getvalue()
            self.assertEqual(struct.unpack(">I", data[:4])[0], len(data) - 4)
            self.assertEqual(peer.decode(data[4:]), reply)
            self.assertEqual(json.loads((root / "operator-request.json").read_text()), request)
            self.assertEqual(json.loads((root / "operator-reply.json").read_text()), reply)
            self.assertTrue((root / "operator-eof").exists())

    def test_missing_truncated_and_oversized_request_refuse_before_connect(self):
        for data in (b"", b"\x00", struct.pack(">I", 1_048_577), b"\x00\x00\x00\x02\xa0"):
            with self.subTest(data=data), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                with self.assertRaises((EOFError, ValueError)):
                    peer.bridge(io.BytesIO(data), io.BytesIO(), root / "absent", root)
                self.assertFalse((root / "operator-eof").exists())


class ReadinessTests(unittest.TestCase):
    def test_delayed_writer_is_invisible_until_atomic_publication(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = root / "operator.sock"
            pending = root / "operator-ready.pending"
            pending.write_text("")  # Deterministically hold the old bad interleaving.
            waiting = threading.Event()
            class Child:
                def poll(self):
                    waiting.set()
                    return None
            result = []
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as server:
                server.bind(str(path))
                thread = threading.Thread(target=lambda: result.append(peer.wait_ready(Child(), root, 2)))
                thread.start()
                self.assertTrue(waiting.wait(1))
                self.assertTrue(thread.is_alive())
                self.assertFalse((root / "operator-ready").exists())
                pending.write_text(str(path))
                pending.replace(root / "operator-ready")
                thread.join(timeout=2)
                self.assertFalse(thread.is_alive())
                self.assertEqual(result, [path])

    def test_invalid_marker_never_becomes_relative_connect(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            class Child:
                def poll(self):
                    return None
            regular = root / "not-socket"
            regular.touch()
            for text in ("", ".", str(regular)):
                (root / "operator-ready").write_text(text)
                with self.subTest(text=text), self.assertRaises(ValueError):
                    peer.wait_ready(Child(), root)

    def test_missing_readiness_requires_live_child_and_bounded_wait(self):
        with tempfile.TemporaryDirectory() as tmp:
            class Child:
                def poll(self):
                    return 1
            with self.assertRaises(RuntimeError):
                peer.wait_ready(Child(), Path(tmp))
            class LiveChild:
                def poll(self):
                    return None
            with self.assertRaises(TimeoutError):
                peer.wait_ready(LiveChild(), Path(tmp), 0)


class ProbeParserTests(unittest.TestCase):
    # Parser controls only; actual syscall traces are required by the live lane.
    ROOT = "/owned/fixture"
    BEGIN = '10 openat(AT_FDCWD, "/owned/fixture/operator-ready.pending", O_WRONLY|O_CREAT, 0666) = 8</owned/fixture/operator-ready.pending>'
    END = '10 openat(AT_FDCWD, "/owned/fixture/operator-request.json", O_RDONLY|O_CLOEXEC) = 8</owned/fixture/operator-request.json>'
    OPENS = ['11 openat(5</owned/fixture/source>, "guest.wat", O_RDONLY|O_NOFOLLOW|O_CLOEXEC) = 6</owned/fixture/source/guest.wat>',
             '11 openat(5</owned/fixture/source>, "manifest.json", O_RDONLY|O_NOFOLLOW|O_CLOEXEC) = 6</owned/fixture/source/manifest.json>']
    TOOLS = ['12 execve("/owned/tool/coglet-transform", ["/owned/tool/coglet-transform", "--source"], 0xabc /* 0 vars */) = 0',
             '12 exit_group(0) = ?',
             '13 execve("/owned/tool/coglet-transform", ["/owned/tool/coglet-transform"], 0xabc /* 0 vars */) = 0',
             '13 exit_group(0) = ?']

    def test_actual_interval_and_transform_success_required(self):
        for case, tools in (("protected-source-substitution", []),
                            ("protected-output-pin-substitution", self.TOOLS)):
            lines = [self.BEGIN, *self.OPENS, *tools, self.END]
            good = "\n".join(lines)
            proof = probe.verify_trace(good, self.ROOT, case)
            self.assertTrue(proof["actual_operator_protected_load_reached_compile"])
            for index in range(len(lines)):
                with self.subTest(case=case, missing=index), self.assertRaises(ValueError):
                    probe.verify_trace("\n".join(lines[:index] + lines[index + 1:]), self.ROOT, case)
        for text in ("\n".join([*self.OPENS, self.BEGIN, self.END]),
                     "\n".join([self.BEGIN, self.END, *self.OPENS])):
            with self.assertRaises(ValueError):
                probe.verify_trace(text, self.ROOT, "protected-source-substitution")
        output = "\n".join([self.BEGIN, *self.OPENS, *self.TOOLS, self.END])
        for bad in (output.replace("exit_group(0)", "exit_group(1)"),
                    output.replace(" = 0", " = -1 ENOENT"),
                    output.replace('"--source"', '"not-source"')):
            with self.assertRaises(ValueError):
                probe.verify_trace(bad, self.ROOT, "protected-output-pin-substitution")
        with self.assertRaises(ValueError):
            probe.verify_trace(output, self.ROOT, "protected-source-substitution")
        with self.assertRaises(ValueError):
            probe.verify_trace(output, self.ROOT, "unknown")


class FailurePhaseTests(unittest.TestCase):
    def test_rewrite_and_gate_failure_phases_cannot_mask_each_other(self):
        p = ProbeParserTests
        rewrite = [*p.TOOLS[:2], p.TOOLS[2], p.TOOLS[3].replace("exit_group(0)", "exit_group(1)")]
        gate = [*p.TOOLS, '14 execve("/owned/tool/coglet-transform-gate", ["/owned/tool/coglet-transform-gate"], 0xabc /* 0 vars */) = 0',
                '14 exit_group(1) = ?']
        for case, tools in (("protected-rewrite-failure", rewrite), ("protected-gate-failure", gate)):
            # Two independently acquired sequential build attempts. Different
            # child PIDs are essential to the unique-exit proof.
            again = [line.replace('12 ', '22 ').replace('13 ', '23 ').replace('14 ', '24 ') for line in tools]
            lines = [p.BEGIN, *p.OPENS, *tools, *p.OPENS, *again, p.END]
            proof = probe.verify_trace("\n".join(lines), p.ROOT, case)
            self.assertTrue(proof["actual_operator_protected_load_reached_compile"])
            for index in range(len(lines)):
                with self.subTest(case=case, missing=index), self.assertRaises(ValueError):
                    probe.verify_trace("\n".join(lines[:index] + lines[index + 1:]), p.ROOT, case)
            for wrong in (tools[:-1], list(reversed(tools)), [*tools, *gate[-2:]],
                          [line.replace("exit_group(1)", "exit_group(0)") for line in tools]):
                with self.subTest(case=case, wrong=wrong), self.assertRaises(ValueError):
                    probe.verify_trace("\n".join([p.BEGIN, *p.OPENS, *wrong, p.END]), p.ROOT, case)
        for case, tools in (("protected-rewrite-failure", gate), ("protected-gate-failure", rewrite)):
            with self.assertRaises(ValueError):
                probe.verify_trace("\n".join([p.BEGIN, *p.OPENS, *tools, p.END]), p.ROOT, case)


class RegistryTests(unittest.TestCase):
    def test_exact_fixture_product_and_unchanged_requests(self):
        registry = tomllib.loads((HERE / "router2-publication.toml").read_text())
        rows = registry["implementations"]
        self.assertEqual({r["name"] for r in rows}, {"router2-reference", "router2-mock"})
        self.assertEqual(len(rows), 2)
        cases = {p.stem for p in (runner.ROOT / "conformance/hub2-publication").glob("*.json")}
        self.assertEqual(cases, set(runner.CASES))
        original = json.loads((runner.ROOT / "conformance/hub2-publication/protected-initial-deploy.json").read_text())
        for row in rows:
            backend = row["name"].removeprefix("router2-")
            self.assertTrue(row["finish_on_eof"])
            self.assertEqual(row["suites"], ["hub2-publication"])
            self.assertEqual(row["peer_roles"], ["operator"])
            self.assertEqual(set(row["fixtures"]), {"hub2-publication." + case for case in cases})
            for case in cases:
                env = row["fixtures"]["hub2-publication." + case]["env"]
                self.assertTrue(all(k.startswith("COGLET_FIXTURE_") and isinstance(v, str)
                                    for k, v in env.items()))
                self.assertEqual(env["COGLET_FIXTURE_IMPLEMENTATION"], backend)
                self.assertEqual(env.get("COGLET_FIXTURE_PUBLICATION_CASE", "protected-initial-deploy"), case)
        for case in cases - {"protected-initial-deploy"}:
            v = json.loads((runner.ROOT / f"conformance/hub2-publication/{case}.json").read_text())
            if case in ("protected-rewrite-failure", "protected-gate-failure"):
                changed = json.loads(json.dumps(v["steps"][0]))
                self.assertNotEqual(changed["send"]["params"]["source_tree"], original["steps"][0]["send"]["params"]["source_tree"])
                changed["send"]["params"]["source_tree"] = original["steps"][0]["send"]["params"]["source_tree"]
                self.assertEqual(changed, original["steps"][0], "only source-tree pin differs for deliberately failing guest")
            else:
                self.assertEqual(v["steps"][0], original["steps"][0], "negative must preserve original request pins")
            self.assertEqual(v["steps"][1]["within_ms"], original["steps"][1]["within_ms"])
            queued = case in ("protected-rewrite-failure", "protected-gate-failure")
            self.assertEqual(v["steps"][1]["expect"]["receipt"], {
                "operation_id": "01" * 16, "state": "queued" if queued else "failed", "step": None,
                "error": None if queued else {"code": "permission_denied", "message": "permission_denied", "retryable": False, "details": {}}})


class ReportTests(unittest.TestCase):
    def test_exact_dual_product_and_all_failure_tags(self):
        rows = [f'<testcase classname="router2-{backend}.hub2-publication" name="{case}"/>'
                for backend in ("reference", "mock") for case in runner.CASES]
        with tempfile.TemporaryDirectory() as tmp:
            report = Path(tmp) / "report.xml"
            def write(items):
                report.write_text("<testsuite>" + "".join(items) + "</testsuite>")
            write(rows)
            self.assertEqual(runner.verify_report(report), 10)
            for missing in range(len(rows)):
                write(rows[:missing] + rows[missing + 1:])
                with self.assertRaises(ValueError):
                    runner.verify_report(report)
            for items in (rows[:1], rows + rows[:1], [rows[0], rows[0]],
                          [r.replace("hub2-publication", "hub2") for r in rows]):
                write(items)
                with self.assertRaises(ValueError):
                    runner.verify_report(report)
            for tag in ("failure", "error", "skipped"):
                write([rows[0].replace("/>", f"><{tag}/></testcase>"), *rows[1:]])
                with self.assertRaises(ValueError):
                    runner.verify_report(report)


if __name__ == "__main__":
    unittest.main()
