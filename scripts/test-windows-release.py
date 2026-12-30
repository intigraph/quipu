#!/usr/bin/env python3
"""Offline Windows archive controls; native execution belongs on Windows CI."""
import hashlib
import importlib.util
from pathlib import Path
import tarfile
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('windows_release', ROOT / 'scripts/ci/windows-release.py')
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)


class WindowsReleaseTests(unittest.TestCase):
    def test_smoke_environment_isolates_parent_configuration(self):
        runtime = dict(SYSTEMROOT='windows', WINDIR='windows', PATH='bin', TEMP='temp', TMP='tmp')
        parent = dict(runtime, UNRELATED_CONFIG='external', QUIPU_DB='parent.db',
                      HOME='parent', XDG_CONFIG_HOME='parent')
        with patch.dict(release.os.environ, parent, clear=True):
            env = release.smoke_environment(Path('isolated'))
        self.assertEqual(env, dict(runtime, HOME='isolated', USERPROFILE='isolated',
                                   APPDATA='isolated', XDG_CONFIG_HOME='isolated'))

    def test_contention_requires_a_lease_error_not_an_arbitrary_failure(self):
        release.require_lease_refusal(SimpleNamespace(
            returncode=1, stdout='', stderr='policy denied: native writer lease: active'))
        for code, error in ((0, 'native writer lease: active'), (1, 'database is locked'),
                            (1, 'invalid RDF base IRI')):
            with self.subTest(code=code, error=error), self.assertRaises(AssertionError):
                release.require_lease_refusal(SimpleNamespace(returncode=code, stdout='', stderr=error))

    def test_archive_contains_the_sibling_pair_alias_and_matching_checksum(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            binaries = root / 'bin'
            binaries.mkdir()
            for filename in ('quipu.exe', 'quipu-server.exe'):
                (binaries / filename).write_bytes(filename.encode())
            name, archive = release.package(ROOT, binaries, 'v1.2.3', root / 'dist')
            self.assertEqual(name, 'quipu-v1.2.3-x86_64-pc-windows-msvc')
            with tarfile.open(archive) as source:
                for filename in ('quipu.exe', 'quipu-server.exe', 'qp.exe'):
                    self.assertTrue(source.getmember(f'{name}/{filename}').isfile())
                self.assertEqual(source.extractfile(f'{name}/qp.exe').read(), b'quipu.exe')
                self.assertEqual(source.extractfile(f'{name}/FEATURES.txt').read(),
                                 (ROOT / 'packaging/FEATURES.txt').read_bytes())
            checksum = archive.with_name(archive.name + '.sha256').read_text()
            self.assertEqual(checksum, f'{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}\n')
            release.verify_download(archive, name)
            archive.write_bytes(archive.read_bytes() + b'corrupted')
            with self.assertRaisesRegex(ValueError, 'checksum'):
                release.verify_download(archive, name)

    def test_missing_companion_cannot_produce_an_archive(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / 'quipu.exe').write_bytes(b'cli only')
            with self.assertRaises(FileNotFoundError):
                release.package(root, root, 'v1.2.3', root / 'dist')
            self.assertEqual(list((root / 'dist').glob('*.tar.gz')), [])


if __name__ == '__main__':
    unittest.main()
