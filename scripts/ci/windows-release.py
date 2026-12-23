#!/usr/bin/env python3
"""Package the native Windows pair and smoke the extracted release, not target/."""
import argparse
import concurrent.futures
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


def verify_download(archive, name):
    """Verify the published bytes and required executable members after download."""
    checksum = archive.with_name(archive.name + '.sha256').read_text(encoding='ascii')
    expected = f'{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}\n'
    if checksum != expected:
        raise ValueError('published archive checksum does not match')
    with tarfile.open(archive) as source:
        for binary in ('quipu.exe', 'quipu-server.exe', 'qp.exe'):
            member = source.getmember(f'{name}/{binary}')
            if not member.isfile() or member.size == 0:
                raise ValueError(f'published archive lacks executable: {binary}')


def smoke_environment(home):
    env = {key: os.environ[key] for key in ('SYSTEMROOT', 'WINDIR', 'PATH', 'TEMP', 'TMP')
           if key in os.environ}
    env.update(HOME=str(home), USERPROFILE=str(home), APPDATA=str(home),
               XDG_CONFIG_HOME=str(home))
    return env


def smoke(archive, name):
    with tempfile.TemporaryDirectory(prefix='quipu-windows-') as temporary:
        root = Path(temporary)
        with tarfile.open(archive) as source:
            source.extractall(root, filter='data')
        binary = root / name / 'quipu.exe'
        server = binary.with_name('quipu-server.exe')
        home = root / 'home'
        home.mkdir()
        env = smoke_environment(home)

        def run(command, **kwargs):
            result = subprocess.run(command, cwd=root, env=env,
                                    capture_output=True, text=True, timeout=60, **kwargs)
            if result.returncode:
                raise RuntimeError(f'{command}: exit {result.returncode}\n'
                                   f'stdout: {result.stdout}\nstderr: {result.stderr}')
            return result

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
        # Wait for each response before advancing initialization or closing stdin.
        # Sending EOF with a queued call can cancel that call before its reply.
        responses = {}
        with tempfile.TemporaryFile(mode='w+') as log, concurrent.futures.ThreadPoolExecutor() as reader:
            proc = subprocess.Popen([str(server), '--mcp-stdio', '--db', str(db)],
                                    cwd=root, env=env, stdin=subprocess.PIPE,
                                    stdout=subprocess.PIPE, stderr=log, text=True)
            try:
                for message in messages:
                    proc.stdin.write(json.dumps(message) + '\n')
                    proc.stdin.flush()
                    if 'id' in message:
                        line = reader.submit(proc.stdout.readline).result(timeout=60)
                        assert line, 'companion ended without a protocol response'
                        response = json.loads(line)
                        assert response['id'] == message['id'], response
                        responses[response['id']] = response
                        if message['id'] == 1:
                            assert 'result' in response, response
                            # Initialization proves the first writable Store is
                            # live. A different process must fail on admission,
                            # not merely fail later on a busy SQLite write.
                            contender = subprocess.run(
                                [str(binary), 'knot', str(turtle), '--db', str(db)],
                                cwd=root, env=env, capture_output=True, text=True, timeout=60)
                            require_lease_refusal(contender)
                            assert proc.poll() is None, 'holder exited during the contention probe'
                            print('Held writer: second writable open refused by native writer lease')
                proc.stdin.close()
                assert proc.wait(timeout=15) == 0
            except BaseException:
                log.seek(0)
                print(log.read())
                raise
            finally:
                if proc.poll() is None:
                    proc.kill()
                proc.wait(timeout=15)
                proc.stdout.close()
                if not proc.stdin.closed:
                    proc.stdin.close()
        assert responses[1]['result']['serverInfo']['name'] == 'quipu', responses
        body = responses[2]['result']
        assert not body.get('isError'), body
        data = json.loads(body['content'][0]['text'])
        assert data['count'] == 1 and data['rows'][0]['value'] == 'persisted', data
        # The same writable command refused above must succeed after the
        # holding companion has exited and released its lifetime lease.
        run([str(binary), 'knot', str(turtle), '--db', str(db)])
        print('Released writer: new writable open succeeded')
        print('Extracted native Windows release: launch, record, restart, MCP recall and lease passed')


def require_lease_refusal(result):
    assert result.returncode != 0, 'second writable open unexpectedly succeeded'
    assert 'native writer lease:' in result.stderr, (
        f'contender failed without the lease error: {result.stdout}\n{result.stderr}')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--tag', required=True)
    parser.add_argument('--verify-download', type=Path)
    args = parser.parse_args()
    if args.verify_download:
        name = f'quipu-{args.tag}-{TARGET}'
        verify_download(args.verify_download / f'{name}.tar.gz', name)
        print('Published Windows archive checksum and executable members verified')
        return
    root = Path(__file__).resolve().parents[2]
    name, archive = package(root, root / 'target' / TARGET / 'release', args.tag, root / 'dist')
    smoke(archive, name)
    if output := os.environ.get('GITHUB_OUTPUT'):
        with open(output, 'a', encoding='utf-8') as stream:
            stream.write(f'name={name}\n')


if __name__ == '__main__':
    main()
