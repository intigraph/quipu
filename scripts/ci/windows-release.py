#!/usr/bin/env python3
"""Package the native Windows pair and smoke the extracted release, not target/."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile

TARGET = 'x86_64-pc-windows-msvc'


def package(root, binaries, tag, dist):
    name = f'quipu-{tag}-{TARGET}'
    directory = dist / name
    directory.mkdir(parents=True)
    for binary in ('quipu.exe', 'quipu-server.exe'):
        shutil.copy2(binaries / binary, directory / binary)
    # Windows installs cannot rely on creating symlinks without privileges.
    shutil.copy2(directory / 'quipu.exe', directory / 'qp.exe')
    for filename in ('README.md', 'LICENSE'):
        shutil.copy2(root / filename, directory / filename)
    (directory / 'FEATURES.txt').write_text(
        'Built with full: shacl, owl, onnx, reactive-reasoner.\n'
        'ONNX embeddings require onnxruntime.dll (ORT_DYLIB_PATH), model files\n'
        'and embedding configuration. Other features need no ONNX runtime.\n',
        encoding='utf-8')
    archive = dist / f'{name}.tar.gz'
    with tarfile.open(archive, 'w:gz') as output:
        output.add(directory, arcname=name)
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    (dist / f'{archive.name}.sha256').write_text(
        f'{digest}  {archive.name}\n', encoding='ascii')
    return name, archive


def smoke(archive, name):
    with tempfile.TemporaryDirectory(prefix='quipu-windows-') as temporary:
        root = Path(temporary)
        with tarfile.open(archive) as source:
            source.extractall(root, filter='data')
        binary = root / name / 'quipu.exe'
        server = binary.with_name('quipu-server.exe')
        env = dict(os.environ)
        for key in list(env):
            if key.startswith('QUIPU_') or key in ('XDG_CONFIG_HOME', 'BOBBIN_CONFIG'):
                env.pop(key)
        home = root / 'home'
        home.mkdir()
        env.update(HOME=str(home), USERPROFILE=str(home), APPDATA=str(home),
                   XDG_CONFIG_HOME=str(home))

        def run(command, **kwargs):
            return subprocess.run(command, cwd=root, env=env, check=True,
                                  capture_output=True, text=True, timeout=60, **kwargs)

        for executable in (binary, server, binary.with_name('qp.exe')):
            run([str(executable), '--version'])
        db = root / 'persistent.db'
        turtle = root / 'record.ttl'
        turtle.write_text('<urn:windows:record> <urn:windows:value> "persisted" .\n')
        run([str(binary), 'knot', str(turtle), '--db', str(db)])
        # A new process opens the same store through the shipped companion.
        query = 'SELECT ?value WHERE { <urn:windows:record> <urn:windows:value> ?value }'
        messages = [
            {'jsonrpc': '2.0', 'id': 1, 'method': 'initialize', 'params': {
                'protocolVersion': '2025-03-26', 'capabilities': {},
                'clientInfo': {'name': 'windows-release-smoke', 'version': '1'}}},
            {'jsonrpc': '2.0', 'method': 'notifications/initialized'},
            {'jsonrpc': '2.0', 'id': 2, 'method': 'tools/call', 'params': {
                'name': 'quipu_query', 'arguments': {'query': query}}},
        ]
        result = run([str(binary), 'mcp', '--db', str(db)],
                     input=''.join(json.dumps(message) + '\n' for message in messages))
        responses = {message['id']: message for line in result.stdout.splitlines()
                     if 'id' in (message := json.loads(line))}
        assert responses[1]['result']['serverInfo']['name'] == 'quipu', responses
        body = responses[2]['result']
        assert not body.get('isError'), body
        data = json.loads(body['content'][0]['text'])
        assert data['count'] == 1 and data['rows'][0]['value'] == 'persisted', data
        print('Extracted native Windows release: launch, record, restart, MCP recall passed')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--tag', required=True)
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[2]
    name, archive = package(root, root / 'target' / TARGET / 'release', args.tag, root / 'dist')
    smoke(archive, name)
    if output := os.environ.get('GITHUB_OUTPUT'):
        with open(output, 'a', encoding='utf-8') as stream:
            stream.write(f'name={name}\n')


if __name__ == '__main__':
    main()
