"""Drive every conformance/speech case through the duplex-audio surface host."""
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import sys
import xml.etree.ElementTree as ET

from coglet_surface.codec import decode, encode
from coglet_surface.transport import frame
from coglet_surface.surface import WIRE
from coglet_sim import host


def test_supervisor_heartbeat_timeout_allows_next_scenario():
    # A silent runtime is a failed session, not a failed supervisor. Use the
    # real transport/SDK timeout rather than injecting an exception into serve.
    with tempfile.TemporaryDirectory(prefix='duplex-timeout-') as directory:
        with host.unix_supervisor(directory) as (wire, control):
            def setup():
                with socket.socket(socket.AF_UNIX) as peer:
                    peer.settimeout(2)
                    peer.connect(str(control))
                    peer.sendall(b'{"case":"duplicate-call"}\n')
                    assert peer.recv(32) == b'ready\n'

            setup()
            with socket.socket(socket.AF_UNIX) as peer:
                peer.settimeout(5)
                peer.connect(str(wire))
                with peer.makefile('rb') as source:
                    size = int.from_bytes(source.read(4), 'big')
                    assert decode(WIRE, source.read(size))['type'] == 'hello'
                    peer.sendall(frame(encode(WIRE, dict(type='hello_reply', body=dict(
                        selection=dict(version='0.1'), correlation_id=host.HELLO_ID)))))
                    # Drain capabilities, grants and health until the real SDK
                    # heartbeat deadline closes this negotiated connection.
                    while header := source.read(4):
                        assert len(header) == 4
                        size = int.from_bytes(header, 'big')
                        assert len(source.read(size)) == size
            setup()
            with socket.socket(socket.AF_UNIX) as peer:
                peer.settimeout(2)
                peer.connect(str(wire))
                with peer.makefile('rb') as source:
                    size = int.from_bytes(source.read(4), 'big')
                    assert decode(WIRE, source.read(size))['type'] == 'hello'


ROOT = Path(__file__).resolve().parents[2]
SPEECH = ROOT / 'conformance/speech'
LABELS = [
    'surface-base',
    'audio-barge-in-stop',
    'audio-over-talk-duck',
    'audio-late-partial-and-stale-revision',
    'speech-handoff-heard-truncation',
    'speech-handoff-work-cancelled',
    'speech-handoff-duplicate-call',
    'speech-handoff-mode-hands-free',
    'speech-handoff-mode-push-to-talk',
]


def _registry(path):
    lines = [
        '[[implementations]]',
        'name = "duplex-audio"',
        'suites = ["speech"]',
        'peer_roles = ["runtime"]',
        'transport = "stdio"',
        'command = ' + json.dumps([sys.executable, '-m', 'coglet_sim.fixture_peer']),
        'fixture_clock = true',
        'fixture_scheduler = true',
    ]
    for label in LABELS:
        lines.append(f'[implementations.fixtures.{label}]')
        lines.append('setup = []')
    path.write_text('\n'.join(lines) + '\n')


def test_every_speech_conformance_case_through_duplex_audio(tmp_path):
    report = tmp_path / 'speech.xml'
    registry = tmp_path / 'impls.toml'
    _registry(registry)
    result = subprocess.run(
        [sys.executable, str(ROOT / 'conformance/run'), '--registry', str(registry),
         '--junit', str(report)],
        cwd=ROOT, env=os.environ.copy(), capture_output=True, text=True, timeout=120,
    )
    assert result.returncode == 0, result.stdout + result.stderr
    cases = ET.parse(report).findall('.//testcase')
    expected = {json.loads(p.read_text())['name'] for p in SPEECH.glob('*.json')}
    executed = {c.attrib['name'] for c in cases if c.find('skipped') is None}
    assert executed == expected
    assert not any(c.find('failure') is not None or c.find('error') is not None for c in cases)
    assert {c.attrib['name'] for c in cases} == expected
