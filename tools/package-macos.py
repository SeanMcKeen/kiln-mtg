#!/usr/bin/env python3
"""Build a relocatable local .app. Never overwrites or publishes a bundle."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import shutil
import struct
import subprocess
import sys

ROOT = Path(__file__).resolve().parent.parent

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True, help='New Kiln.app path')
    parser.add_argument('--no-build', action='store_true')
    args = parser.parse_args()
    if sys.platform != 'darwin':
        parser.error('macOS bundling requires macOS')
    output = args.output.expanduser().absolute()
    if output.suffix != '.app' or output.exists() or output.is_symlink():
        parser.error('output must be a new .app path; existing bundles are never replaced')
    if not args.no_build:
        for command in [
            ['npm', 'run', 'build', '--prefix', 'ui'],
            ['cargo', 'build', '--locked', '--release', '-p', 'kiln-mtg'],
            ['cargo', 'build', '--locked', '--release', '--manifest-path', 'ui/desktop/Cargo.toml'],
        ]:
            subprocess.run(command, cwd=ROOT, check=True)
    desktop_info = subprocess.run(
        [str(ROOT / 'ui/desktop/target/release/kiln-desktop'), '--build-info'],
        cwd=ROOT, check=True, text=True, capture_output=True, timeout=10)
    info = json.loads(desktop_info.stdout)
    if info.get('qa_fixtures_enabled') or not info.get('native_guest'):
        parser.error('build the production desktop without qa-fixtures before packaging')
    # A partially built directory is never named .app until it is complete.
    staging = output.with_name(output.name + '.partial')
    staging.mkdir(parents=True, mode=0o700)
    contents = staging / 'Contents'
    binaries = contents / 'MacOS'
    resources = contents / 'Resources'
    binaries.mkdir(parents=True)
    resources.mkdir()
    try:
        for source, name in [('target/release/kiln', 'kiln'),
                             ('ui/desktop/target/release/kiln-desktop', 'kiln-desktop')]:
            shutil.copy2(ROOT / source, binaries / name)
            (binaries / name).chmod(0o755)
        shutil.copytree(ROOT / 'cards/defs', resources / 'cards/defs')
        shutil.copytree(ROOT / 'tests/scenarios-real', resources / 'tests/scenarios-real')
        for filename in ['LICENSE-MIT', 'LICENSE-APACHE']:
            if (ROOT / filename).is_file():
                shutil.copy2(ROOT / filename, resources / filename)
        png = (ROOT / 'ui/native-bench/icons/icon.png').read_bytes()
        (resources / 'Kiln.icns').write_bytes(b'icns' + struct.pack('>I', 16 + len(png))
                                            + b'ic07' + struct.pack('>I', 8 + len(png)) + png)
        with (contents / 'Info.plist').open('wb') as stream:
            plistlib.dump({'CFBundleName': 'Kiln', 'CFBundleDisplayName': 'Kiln',
                          'CFBundleExecutable': 'kiln-desktop', 'CFBundleIdentifier': 'dev.kiln.workbench',
                          'CFBundlePackageType': 'APPL', 'CFBundleVersion': '0.1.0',
                          'CFBundleShortVersionString': '0.1.0', 'CFBundleIconFile': 'Kiln.icns',
                          'LSMinimumSystemVersion': '13.0', 'NSHighResolutionCapable': True,
                          'NSPrincipalClass': 'NSApplication'}, stream)
        for executable in [binaries / 'kiln', binaries / 'kiln-desktop']:
            subprocess.run(['codesign', '--force', '--sign', '-', str(executable)], check=True)
        manifest = {str(path.relative_to(contents)): hashlib.sha256(path.read_bytes()).hexdigest()
                    for path in sorted(contents.rglob('*')) if path.is_file() and path != binaries / 'kiln-desktop'
                    and '_CodeSignature' not in path.relative_to(contents).parts}
        (resources / 'bundle-manifest.json').write_text(json.dumps({
            'format': 'kiln-local-bundle/1', 'files': manifest,
            'signing': 'local ad hoc; no publisher identity or notarization',
            'entry_executable_integrity': 'codesign --verify --deep --strict; its signature seals this manifest',
            'card_data': 'not included; select an existing user-provided card database',
            'updates': 'manual side-by-side installation; never replace an active engine',
        }, indent=2) + '\n')
        subprocess.run(['codesign', '--force', '--sign', '-', str(staging)], check=True)
        subprocess.run(['codesign', '--verify', '--deep', '--strict', str(staging)], check=True)
        # User chose a new destination. Do not replace a concurrent publisher.
        if output.exists() or output.is_symlink():
            raise RuntimeError('output appeared while packaging; refusing to replace it')
        staging.rename(output)
        print(output)
    except BaseException:
        print(f'Packaging failed; diagnostic staging retained at {staging}', file=sys.stderr)
        raise

if __name__ == '__main__':
    main()
