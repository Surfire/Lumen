"""Exercise the release example with the actual child process and stdio pipes."""

import json
import os
from pathlib import Path
import subprocess
import unittest


ROOT = Path(__file__).resolve().parents[2]
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
BINARY = TARGET / "release" / "examples" / ("plugin_command.exe" if os.name == "nt" else "plugin_command")


def run(data, *args):
    return subprocess.run(
        [BINARY, *args], input=data, capture_output=True, timeout=10, check=False
    )


def request(method, number, params):
    return json.dumps({"jsonrpc": "2.0", "method": method, "id": number, "params": params}).encode() + b"\n"


INIT = request("initialize", 11, {"protocolVersion": "2024-11-05"})
ACK = b'{"jsonrpc":"2.0","method":"notifications/initialized"}\n'


class ProtocolTest(unittest.TestCase):
    def test_unapproved_text_cannot_grant_itself_access(self):
        payload = b'{"grant":"input.text","command":"text_stats","text":"private"}'
        result = run(payload)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"permission denied", result.stderr)
        self.assertNotIn(b"private", result.stderr)
        self.assertEqual(result.stdout, b"")

    def test_host_runs_one_shot_rust_worker_and_renders_counts(self):
        delivered = run("你好\nA🙂\n".encode(), "grant-text")
        self.assertEqual(delivered.returncode, 0, delivered.stderr)
        self.assertEqual(json.loads(delivered.stdout), {"characters": 6, "lines": 2})

    def test_exact_limit_and_escaped_controls_survive_the_transport(self):
        maximum = run(b"\0" * 4096, "grant-text")
        self.assertEqual(maximum.returncode, 0, maximum.stderr)
        self.assertEqual(json.loads(maximum.stdout), {"characters": 4096, "lines": 1})
        for data in [b"a" * 4097, b"\xff"]:
            with self.subTest(size=len(data)):
                rejected = run(data, "grant-text")
                self.assertNotEqual(rejected.returncode, 0)
                self.assertEqual(rejected.stdout, b"")

    def test_worker_correlates_ids_and_exits_after_one_command(self):
        call = request("tools/call", 23, {"name": "text_stats", "arguments": {"text": "test"}})
        proc = run(INIT + ACK + call + call, "worker")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        replies = [json.loads(line) for line in proc.stdout.splitlines()]
        self.assertEqual([r["id"] for r in replies], [11, 23])
        output = replies[1]["result"]["content"]
        self.assertEqual(len(output), 1)
        self.assertEqual(json.loads(output[0]["text"]), {"characters": 4, "lines": 1})

    def test_worker_rejects_out_of_order_or_undeclared_requests(self):
        for data in [
            ACK,
            b"x" * 32769,
            INIT + ACK + request("tools/call", 32, {"name": "shell", "arguments": {}}),
            INIT + ACK + request("tools/call", 32, {
                "name": "text_stats", "arguments": {"text": "", "clipboard": True},
            }),
        ]:
            with self.subTest(size=len(data)):
                proc = run(data, "worker")
                self.assertNotEqual(proc.returncode, 0)
                self.assertNotIn(b'"content"', proc.stdout)


if __name__ == "__main__":
    unittest.main()
