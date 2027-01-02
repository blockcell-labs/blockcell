#!/usr/bin/env python3
"""Sync release metadata from Cargo.toml, or check it without writing files."""

import argparse
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import re
import sys
import tomllib


ROOT = Path(__file__).resolve().parents[1]


def validate(version):
    number = r'(?:0|[1-9][0-9]*)'
    label = rf'(?:{number}|[0-9]*[A-Za-z-][0-9A-Za-z-]*)'
    if not re.fullmatch(rf'{number}\.{number}\.{number}(?:-{label}(?:\.{label})*)?', version):
        raise ValueError(f'Invalid release version: {version!r}. Expected X.Y.Z or X.Y.Z-rc.1')


def cargo_versions(path, text, version):
    expected = tomllib.loads(text)
    if path.name == 'Cargo.lock':
        header = '[[package]]'
        sections = text.split(header)
        packages = expected['package']
        if len(sections) != len(packages) + 1:
            raise ValueError(f'Unexpected lockfile format: {path}')
        targets = {index: package for index, package in enumerate(packages, 1)
                   if 'source' not in package and re.fullmatch('blockcell(-.+)?', package['name'])}
        required = 'blockcell-desktop' if path.parent.name == 'src-tauri' else 'blockcell'
        if required not in {package['name'] for package in targets.values()}:
            raise ValueError(f'Missing local package {required} in {path}')
    else:
        workspace = path.parent == ROOT
        header = '[workspace.package]' if workspace else '[package]'
        sections = text.split(header, 1)
        if len(sections) != 2:
            raise ValueError(f'Missing {header} in {path}')
        targets = {1: expected['workspace']['package'] if workspace else expected['package']}
    for index, package in targets.items():
        package['version'] = version
        sections[index] = re.sub(r'(?m)^(version\s*=\s*)"[^"]+"', rf'\g<1>"{version}"', sections[index], count=1)
    updated = header.join(sections)
    if tomllib.loads(updated) != expected:
        raise ValueError(f'Cannot safely update version in {path}')
    return updated


def json_versions(path, text, version):
    expected = json.loads(text)
    expected['version'] = version
    locked = path.name == 'package-lock.json'
    if locked:
        expected['packages']['']['version'] = version
    updated = re.sub(r'(?m)^(\s*"version"\s*:\s*)"[^"]+"', rf'\g<1>"{version}"', text, count=2 if locked else 1)
    if json.loads(updated) != expected:
        raise ValueError(f'Cannot safely update version in {path}')
    return updated


def plan(version):
    changes = {}

    def stage(path, content):
        encoded = content.encode()
        if path.read_bytes() != encoded:
            changes[path] = encoded

    for directory in (ROOT, ROOT / 'desktop/src-tauri'):
        for name in ('Cargo.toml', 'Cargo.lock'):
            path = directory / name
            stage(path, cargo_versions(path, path.read_bytes().decode(), version))

    paths = [ROOT / 'desktop/src-tauri/tauri.conf.json']
    frontends = ['desktop', 'webui-v2', 'webui']
    site = ROOT / 'website/package.json'
    if site.is_file() and site.resolve().is_relative_to(ROOT) and json.loads(site.read_bytes()).get('name') == 'blockcell-website':
        frontends.append('website')
    for frontend in frontends:
        paths.extend([ROOT / frontend / 'package.json', ROOT / frontend / 'package-lock.json'])
    for path in paths:
        stage(path, json_versions(path, path.read_bytes().decode(), version))

    hashes = ROOT / 'webui/dist/source-hashes.txt'
    entries = hashes.read_text()
    for name in ('package.json', 'package-lock.json'):
        path = ROOT / 'webui' / name
        current = path.read_bytes()
        old = f'{hashlib.sha256(current).hexdigest()}  {name}\n'
        new = f'{hashlib.sha256(changes.get(path, current)).hexdigest()}  {name}\n'
        if old not in entries and new not in entries:
            raise ValueError(f'Stale webui/{name} hash. Rebuild webui before updating the version.')
        entries = entries.replace(old, new)
    stage(hashes, entries)

    path = ROOT / 'manifest.json'
    manifest = json.loads(path.read_bytes())
    if manifest['version'] != f'v{version}':
        if manifest['artifacts']:
            raise ValueError('Refusing to overwrite an updater manifest containing release artifacts')
        manifest['version'] = f'v{version}'
        manifest['publishedAt'] = datetime.now(timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ')
        stage(path, json.dumps(manifest, indent=2, ensure_ascii=False) + '\n')
    return changes


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('version', nargs='?', help='New release version, with or without v (default: sync from Cargo.toml)')
    parser.add_argument('--check', action='store_true', help='Print the workspace version; fail on stale metadata')
    args = parser.parse_args()
    if args.check and args.version:
        parser.error('--check reads the version from Cargo.toml; do not supply a version')
    current = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']['package']['version']
    version = args.version.removeprefix('v') if args.version else current
    validate(version)
    changes = plan(version)
    if args.check:
        if changes:
            files = ', '.join(str(path.relative_to(ROOT)) for path in changes)
            raise ValueError(f'Expected {version} in {files}. Run make version to synchronize.')
        print(version)
        return
    for path, content in changes.items():
        path.write_bytes(content)
        print(path.relative_to(ROOT))
    print(f'BlockCell v{version}: {len(changes)} file(s) updated')


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, KeyError) as error:
        sys.exit(f'Release version: {error}')
