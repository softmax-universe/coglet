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


class ReportTests(unittest.TestCase):
    def test_exact_dual_product_and_all_failure_tags(self):
        rows = ['<testcase classname="router2-reference.hub2-publication" name="protected-initial-deploy"/>',
                '<testcase classname="router2-mock.hub2-publication" name="protected-initial-deploy"/>']
        with tempfile.TemporaryDirectory() as tmp:
            report = Path(tmp) / "report.xml"
            def write(items):
                report.write_text("<testsuite>" + "".join(items) + "</testsuite>")
            write(rows)
            self.assertEqual(runner.verify_report(report), 2)
            for items in (rows[:1], rows + rows[:1], [rows[0], rows[0]],
                          [r.replace("hub2-publication", "hub2") for r in rows]):
                write(items)
                with self.assertRaises(ValueError):
                    runner.verify_report(report)
            for tag in ("failure", "error", "skipped"):
                write([rows[0].replace("/>", f"><{tag}/></testcase>"), rows[1]])
                with self.assertRaises(ValueError):
                    runner.verify_report(report)


if __name__ == "__main__":
    unittest.main()
