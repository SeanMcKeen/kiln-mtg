#!/usr/bin/env python3
"""Verify a local .app's signatures/resources and real IPC outside its checkout."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import selectors
import subprocess
import uuid


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--app', type=Path, required=True)
    parser.add_argument('--db', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--require-capability', action='append', default=[])
    args = parser.parse_args()
    app, db = args.app.resolve(strict=True), args.db.resolve(strict=True)
    output = args.output.absolute()
    output.mkdir(mode=0o700, exist_ok=False)
    contents = app / 'Contents'
    manifest = json.loads((contents / 'Resources/bundle-manifest.json').read_text())
    for relative, expected in manifest['files'].items():
        assert hashlib.sha256((contents / relative).read_bytes()).hexdigest() == expected, relative
    subprocess.run(['codesign', '--verify', '--deep', '--strict', str(app)], check=True)
    engine = contents / 'MacOS/kiln'
    desktop = contents / 'MacOS/kiln-desktop'
    environment = dict(os.environ)
    environment.pop('KILN_ENGINE', None)  # Verify sibling engine discovery.
    workspace = output / 'workspace'
    bridge = subprocess.Popen([str(desktop), '--stdio-bridge'], cwd=output,
                              env=environment, text=True, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        def invoke(command, values, sequence):
            bridge.stdin.write(json.dumps({'id': sequence, 'call': {'command': command, 'args': values}}) + '\n')
            bridge.stdin.flush()
            with selectors.DefaultSelector() as selector:
                selector.register(bridge.stdout, selectors.EVENT_READ)
                if not selector.select(30):
                    raise TimeoutError('bundle IPC reply')
                response = json.loads(bridge.stdout.readline())
            assert 'error' not in response, response
            return response['result']
        opened = invoke('open_workspace', {'path': str(workspace), 'dbPath': str(db)}, 1)
        info = invoke('workspace_command', {'generation': opened['generation'], 'request': {
            'protocol': 'kiln-workspace/1', 'request_id': str(uuid.uuid4()),
            'method': 'tools.inspect', 'params': {'operation': 'data'}}}, 2)
        assert int(info['cards']) > 0
        assert 'sessions.create' in opened['hello']['capabilities']
        for capability in args.require_capability:
            assert capability in opened['hello']['capabilities'], capability
        summary = {'passed': True, 'scope': 'relocated bundle signatures/resources/real IPC; no graphics claim',
                   'checks': ['resource manifest', 'ad-hoc signature verification', 'launch cwd outside checkout',
                              'sibling engine discovery', 'service autostart', 'installed card data and play capability'],
                   'required_capabilities': args.require_capability, 'engine_build': info['engine_build'], 'app': str(app)}
        (output / 'summary.json').write_text(json.dumps(summary, indent=2) + '\n')
        print(json.dumps(summary, indent=2))
    finally:
        bridge.stdin.close()
        try:
            bridge.wait(10)
        except subprocess.TimeoutExpired:
            bridge.terminate()
            bridge.wait(10)
        subprocess.run([str(engine), 'service', 'stop', '--workspace', str(workspace), '--json'],
                       cwd=output, capture_output=True, text=True, timeout=30)


if __name__ == '__main__':
    main()
