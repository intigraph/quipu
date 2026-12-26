"""Counterexamples for the existing-target CI integration, without network."""
from http.client import HTTPResponse
from io import BytesIO
from urllib.error import HTTPError, URLError
import importlib.util
import json
import hashlib
import subprocess
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

spec = importlib.util.spec_from_file_location('ci', Path(__file__).with_name('shape-propagation-ci.py'))
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)


class RemoteSource(unittest.TestCase):
    def setUp(self):
        for target, name, attr in [(m.urllib.request, 'urlopen', 'open_url'),
                                   (m.time, 'sleep', 'sleep')]:
            mock = patch.object(target, name)
            self.addCleanup(mock.stop)
            setattr(self, attr, mock.start())
        for change in (patch.dict(m.PINS, {'fixture': 'a'*40}, clear=True),
                       patch.dict(m.os.environ, {'QUIPU_PROPAGATION_FIXTURE_REPO': ''})):
            self.addCleanup(change.stop)
            change.start()

    def read(self):
        return m.source_file('fixture', 'source.ttl')

    @staticmethod
    def response(body, length=None):
        sock = Mock()
        headers = b'' if length is None else f'Content-Length: {length}\r\n'.encode()
        sock.makefile.return_value = BytesIO(b'HTTP/1.1 200 OK\r\n' + headers + b'\r\n' + body)
        response = HTTPResponse(sock)
        response.begin()
        return response

    def test_early_eof_never_returns_a_prefix(self):
        self.open_url.return_value = self.response(b'x'*20, 100)
        with self.assertRaisesRegex(OSError, '1 attempt.*20 bytes read.*80 more'):
            self.read()
        self.open_url.assert_called_once()
        self.sleep.assert_not_called()

    def test_alarm_interrupts_read_and_is_cleared(self):
        response = self.response(b'ok', 2)
        self.open_url.return_value = response
        previous = m.signal.getsignal(m.signal.SIGALRM)

        def blocked(limit):
            self.assertGreater(m.signal.getitimer(m.signal.ITIMER_REAL)[0], 0)
            m.signal.raise_signal(m.signal.SIGALRM)
            self.fail('read continued after deadline')

        response.read = blocked
        with self.assertRaisesRegex(OSError, '1 attempt.*deadline'):
            self.read()
        self.assertEqual(m.signal.getitimer(m.signal.ITIMER_REAL)[0], 0)
        self.assertIs(m.signal.getsignal(m.signal.SIGALRM), previous)
        self.sleep.assert_not_called()

    def test_slow_success_misses_deadline(self):
        response = self.response(b'payload', 7)
        read = response.read
        self.open_url.return_value = response
        with patch.object(m.time, 'monotonic', return_value=0) as clock:
            def trickle(limit):
                data = bytearray()
                while len(data) < limit and (byte := read(1)):
                    clock.return_value += 10
                    data.extend(byte)
                return bytes(data)

            response.read = trickle
            with self.assertRaisesRegex(OSError, '1 attempt.*deadline'):
                self.read()
        self.open_url.assert_called_once()
        self.sleep.assert_not_called()

    def test_transient_fault_then_success(self):
        for error in [HTTPError('url', 503, 'busy', {}, None),
                      HTTPError('url', 429, 'limited', {}, None),
                      URLError('offline'), TimeoutError(), ConnectionResetError()]:
            with self.subTest(error=error):
                self.open_url.side_effect = [error, self.response(b'ok', 2)]
                self.assertEqual(self.read(), b'ok')
                self.sleep.assert_called_once()
                self.sleep.reset_mock()

    def test_persistent_503_stays_fatal(self):
        self.open_url.side_effect = HTTPError('url', 503, 'busy', {}, None)
        with self.assertRaisesRegex(OSError, '4 attempt.*503.*busy'):
            self.read()
        self.assertEqual(self.open_url.call_count, 4)
        self.assertEqual(self.sleep.call_count, 3)

    def test_404_fails_immediately(self):
        self.open_url.side_effect = HTTPError('url', 404, 'missing', {}, None)
        with self.assertRaises(HTTPError):
            self.read()
        self.open_url.assert_called_once()
        self.sleep.assert_not_called()

    def test_size_limit_fails_immediately(self):
        self.open_url.return_value = self.response(b'x' * (2*1024*1024 + 1))
        with self.assertRaisesRegex(ValueError, 'read budget'):
            self.read()
        self.open_url.assert_called_once()
        self.sleep.assert_not_called()

    def test_deadline_limits_timeout_and_stops_retries(self):
        self.open_url.side_effect = TimeoutError('slow')
        with patch.object(m.time, 'monotonic', side_effect=[0, 55, 56, 60]):
            with self.assertRaisesRegex(OSError, '2 attempt.*slow'):
                self.read()
        self.assertEqual(self.open_url.call_args.kwargs['timeout'], 4)
        self.sleep.assert_called_once()


class ExistingTarget(unittest.TestCase):
    def test_actual_git_delta_retains_full_warning_and_exact_cq_evidence(self):
        with tempfile.TemporaryDirectory() as directory:
            repo = Path(directory)
            def git(*args):
                return subprocess.check_output(['git', '-C', str(repo), *args], stderr=subprocess.DEVNULL).decode().strip()
            git('init'); git('config', 'user.name', 'Fixture'); git('config', 'user.email', 'fixture@example.org')
            (repo/'shapes').mkdir()
            shape = repo/'shapes/test.ttl'
            prefix = '@prefix x: <https://example.org/> . @prefix sh: <http://www.w3.org/ns/shacl#> . '
            shape.write_text(prefix)
            git('add', '.'); git('commit', '-m', 'base'); base = git('rev-parse', 'HEAD')
            shape.write_text(prefix+'x:S a sh:NodeShape; sh:targetClass x:C .')
            git('add', '.'); git('commit', '-m', 'new shape'); head = git('rev-parse', 'HEAD')
            query = b'{"query":"ASK { ?s ?p ?o }"}'
            def fetch(url):
                return b'@prefix x: <https://example.org/> . x:Term a <http://www.w3.org/2000/01/rdf-schema#Class> .' if url.endswith('/ns.ttl') else query
            warning = m.report(repo, base, head, {'entries': []}, fetch=fetch)
            self.assertEqual((warning['base'], warning['head'], warning['gaps']), (base, head, 2))
            rows = [{'iri': row['iri'], 'definition_sha256': row['after']['sha256'],
                     'disposition': 'mapped', 'term': 'https://example.org/Term',
                     'cq': {'path': 'competency/query.json', 'sha256': hashlib.sha256(query).hexdigest()}}
                    for row in warning['changes']]
            resolved = m.report(repo, base, head, {'entries': rows}, fetch=fetch)
            self.assertEqual(resolved['gaps'], 0)
            self.assertEqual(len(resolved['inputs']), 2)
            self.assertEqual(resolved['mode'], 'WARN')
            self.assertFalse(any('schema' in str(p) for p in repo.iterdir()))

    def test_source_is_immutable_and_unsafe_paths_never_fetch(self):
        urls = []
        self.assertEqual(m.source_file('quechua', 'ns.ttl', fetch=lambda u: urls.append(u) or b'ok'), b'ok')
        self.assertIn(m.PINS['quechua'], urls[0])
        for repo, path in [('other', 'ns.ttl'), ('camayoc', '../escape'), ('camayoc', '/absolute'),
                           ('camayoc', 'a?token=x'), ('camayoc', 'a\\b')]:
            with self.assertRaises(ValueError):
                m.source_file(repo, path, fetch=lambda _: self.fail('unexpected fetch'))

    def test_oversize_or_unreadable_input_is_not_a_warning_success(self):
        with self.assertRaises(ValueError):
            m.source_file('quechua', 'ns.ttl', fetch=lambda _: b'x'*(2*1024*1024+1))
        def refused(_): raise OSError('refused')
        with self.assertRaises(OSError): m.source_file('quechua', 'ns.ttl', fetch=refused)

    def test_explicit_local_source_uses_pinned_objects_and_never_falls_back(self):
        with patch.dict(m.os.environ, {'QUIPU_PROPAGATION_QUECHUA_REPO': '/fixture/source'}), \
             patch.object(m.audit, 'git', return_value=b'pinned') as read, \
             patch.object(m.urllib.request, 'urlopen', side_effect=AssertionError('network')):
            self.assertEqual(m.source_file('quechua', 'ns.ttl'), b'pinned')
            self.assertEqual(read.call_args.args[1:], ('show', m.PINS['quechua']+':ns.ttl'))
            read.side_effect = OSError('missing immutable object')
            with self.assertRaises(OSError): m.source_file('quechua', 'ns.ttl')

    def test_wrong_event_head_and_invalid_base_stop(self):
        with tempfile.TemporaryDirectory() as directory:
            p = Path(directory)/'event.json'; p.write_text(json.dumps({'before': 'not-a-sha'}))
            env = {'GITHUB_ACTIONS': 'true', 'GITHUB_SHA': 'b'*40, 'GITHUB_EVENT_PATH': str(p)}
            with patch.object(m.audit, 'git', return_value=('a'*40).encode()):
                with self.assertRaises(ValueError): m.revision_range(Path('.'), env)
                env['GITHUB_SHA'] = 'a'*40
                with self.assertRaises(ValueError): m.revision_range(Path('.'), env)

    def test_shallow_source_is_fetched_only_in_ci_and_failure_propagates(self):
        with tempfile.TemporaryDirectory() as directory:
            p = Path(directory)/'event.json'; p.write_text(json.dumps({'before': 'b'*40}))
            env = {'GITHUB_ACTIONS': 'true', 'GITHUB_SHA': 'a'*40, 'GITHUB_EVENT_PATH': str(p)}
            with patch.object(m.audit, 'git', side_effect=[b'a'*40, b'true']), \
                 patch.object(m.subprocess, 'run', side_effect=OSError('fetch refused')):
                with self.assertRaises(OSError): m.revision_range(Path('.'), env)

    def test_real_shallow_event_ranges_fetch_before_resolving_parent(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root/'source'; source.mkdir()
            def git(repo, *args):
                return subprocess.check_output(['git', '-C', str(repo), *args],
                                               stderr=subprocess.DEVNULL).decode().strip()
            git(source, 'init')
            git(source, 'config', 'user.name', 'Fixture')
            git(source, 'config', 'user.email', 'fixture@example.org')
            for content in ('base', 'parent', 'head'):
                (source/'fixture').write_text(content)
                git(source, 'add', '.'); git(source, 'commit', '-m', content)
            head = git(source, 'rev-parse', 'HEAD')
            parent = git(source, 'rev-parse', 'HEAD^')
            base = git(source, 'rev-parse', 'HEAD^^')
            cases = [('schedule', {}, parent), ('workflow_dispatch', {}, parent),
                     ('push-zero', {'before': '0'*40}, parent),
                     ('push', {'before': base}, base),
                     ('pull_request', {'pull_request': {'base': {'sha': base}}}, base),
                     ('missing-base', {'before': 'f'*40}, None)]
            for name, event, expected in cases:
                with self.subTest(event=name):
                    checkout = root/name
                    subprocess.run(['git', 'clone', '--quiet', '--depth', '1',
                                    source.as_uri(), str(checkout)], check=True)
                    self.assertEqual(git(checkout, 'rev-parse', '--is-shallow-repository'), 'true')
                    event_path = root/'event.json'; event_path.write_text(json.dumps(event))
                    env = {'GITHUB_ACTIONS': 'true', 'GITHUB_SHA': head,
                           'GITHUB_EVENT_NAME': name, 'GITHUB_EVENT_PATH': str(event_path)}
                    if expected is None:
                        with self.assertRaises(subprocess.CalledProcessError):
                            m.revision_range(checkout, env)
                    else:
                        self.assertEqual(m.revision_range(checkout, env), (expected, head))
                    self.assertEqual(git(checkout, 'rev-parse', '--is-shallow-repository'), 'false')

    def test_shallow_no_base_fetch_refusal_remains_fatal(self):
        with tempfile.TemporaryDirectory() as directory:
            event = Path(directory)/'event.json'; event.write_text('{}')
            env = {'GITHUB_ACTIONS': 'true', 'GITHUB_SHA': 'a'*40,
                   'GITHUB_EVENT_PATH': str(event)}
            with patch.object(m.audit, 'git', side_effect=[b'a'*40, b'true']) as read, \
                 patch.object(m.subprocess, 'run', side_effect=OSError('fetch refused')):
                with self.assertRaisesRegex(OSError, 'fetch refused'):
                    m.revision_range(Path('.'), env)
                self.assertEqual(read.call_count, 2)  # no fallback parent after a failed fetch

    def test_shallow_invalid_base_refuses_before_fetch(self):
        with tempfile.TemporaryDirectory() as directory:
            event = Path(directory)/'event.json'; event.write_text('{"before":"invalid"}')
            env = {'GITHUB_ACTIONS': 'true', 'GITHUB_SHA': 'a'*40,
                   'GITHUB_EVENT_PATH': str(event)}
            with patch.object(m.audit, 'git', return_value=b'a'*40), \
                 patch.object(m.subprocess, 'run', side_effect=AssertionError('unexpected fetch')):
                with self.assertRaisesRegex(ValueError, 'invalid event base'):
                    m.revision_range(Path('.'), env)


if __name__ == '__main__': unittest.main()
