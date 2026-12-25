#!/usr/bin/env python3
"""Real workflow topology plus fail-closed nightly publication controls.

# arming: ci Pre-commit checks; agent-invoked offline, no external writes.
"""
import copy
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import yaml

ROOT = Path(__file__).resolve().parents[1]


def module(name, file):
    spec = importlib.util.spec_from_file_location(name, ROOT / 'scripts/ci' / file)
    result = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(result)
    return result


night = module('night', 'nightly-result.py')
paths = module('paths', 'pr-surfaces.py')
# The declared change-class map (aegis-659) runs inside this suite so the CI
# Pre-commit checks job proves it without a workflow edit.
change_class_tests = module('change_class_tests', 'test_change_class.py')
for _name in ['MapContract', 'Classify', 'Evidence', 'Gate', 'Wiring', 'ShaclContext', 'Lane', 'Events']:
    globals()['ChangeClass' + _name] = getattr(change_class_tests, _name)


def workflow(name):
    return yaml.safe_load((ROOT / '.github/workflows' / name).read_text())


class WorkflowContract(unittest.TestCase):
    def test_required_checks_and_quick_controls_remain(self):
        ci = workflow('ci.yml')['jobs']
        self.assertEqual(ci['fmt']['name'], 'Format')
        # `Test (shacl)` is the verdict over the shacl and OWL suites, not a leg.
        for job, prefix, legs in [('clippy', 'Clippy', ['default', 'shacl']),
                                  ('test', 'Test', ['default'])]:
            self.assertEqual(ci[job]['name'], prefix + ' (${{ matrix.name }})')
            self.assertEqual([entry['name'] for entry in ci[job]['strategy']['matrix']['include']],
                             legs)
        self.assertEqual(ci['test-shacl-verdict']['name'], 'Test (shacl)')
        self.assertEqual(ci['build']['name'], 'Build')
        self.assertEqual(ci['release-correctness']['name'], 'Release correctness')
        # These run on drafts too; only the change class (aegis-659) can skip them.
        for job in ['generated-docs', 'source-size', 'shacl-write-path']:
            self.assertNotIn('draft', ci[job]['if'])
            self.assertIn('needs.classify.outputs', ci[job]['if'])
        self.assertIn('generated-docs', ci['release-correctness']['needs'])
        self.assertIn('python3 scripts/test_ci_fanout.py', json.dumps(ci['check']))
        for job in ['query-builders', 'check', 'repository-pendant-source', 'lint-markdown']:
            self.assertNotIn("github.event_name == 'schedule'", ci[job].get('if', ''))
        for file in ['signing-core.yml', 'install.yml', 'pendant-review.yml', 'changelog-check.yml']:
            doc = workflow(file)
            self.assertIn('pull_request', doc.get('on', doc.get(True)))

    def test_release_artifacts_are_off_pr_and_gate_crates(self):
        for file, jobs in [('windows-native.yml', ['windows-native']),
                           ('pendant-review.yml', ['review']),
                           ('python-bindings.yml', ['platforms', 'wheels', 'sdist', 'lint'])]:
            doc = workflow(file)
            self.assertEqual(doc['jobs']['release-surfaces']['uses'],
                             './.github/workflows/release-surfaces.yml')
            for job in jobs:
                spec = doc['jobs'][job]
                self.assertIn('release-surfaces', spec['needs'])
                self.assertIn("needs.release-surfaces.outputs.heavy == 'true'", spec['if'])
        release = workflow('release.yml')['jobs']
        self.assertIn('python-packages', release['crates']['needs'])
        self.assertIn("needs.python-packages.result == 'success'", release['crates']['if'])
        self.assertIn('python-packages', release['crates-not-published']['needs'])
        packages = workflow('python-bindings.yml')['jobs']
        for job in ['platforms', 'wheels', 'sdist', 'test-wheels', 'test-sdist', 'lint']:
            checkout = next(s for s in packages[job]['steps']
                            if s.get('uses') == 'actions/checkout@v4')
            self.assertEqual(checkout['with']['ref'], '${{ inputs.release_tag || github.sha }}')
        self.assertEqual(set(packages['attach-packages']['needs']),
                         {'wheels', 'sdist', 'test-wheels', 'test-sdist', 'lint'})

    def test_heavy_nightly_only_and_single_schedule(self):
        ci = workflow('ci.yml')['jobs']
        condition = "${{ github.event_name == 'schedule' || github.event_name == 'workflow_dispatch' }}"
        for job in ['bundled-runtime', 'extended-features', 'build-full', 'load-test', 'query-perf', 'kani']:
            self.assertEqual(ci[job]['if'], condition)
        for file in ['python-bindings.yml', 'merge-load.yml', 'conformance.yml']:
            trigger = workflow(file).get('on', workflow(file).get(True))
            self.assertIn('workflow_call', trigger)
            self.assertNotIn('schedule', trigger)
        self.assertEqual(set(ci['nightly-gate']['needs']), night.SUITES)
        self.assertIn('always()', ci['nightly-gate']['if'])
        self.assertEqual(ci['nightly-publish']['needs'], 'nightly-gate')
        self.assertEqual(ci['nightly-publish']['if'],
                         "${{ !cancelled() && needs.nightly-gate.result == 'success' && "
                         "github.event_name == 'schedule' && github.ref == 'refs/heads/main' }}")
        self.assertIn('always()', ci['nightly-failure']['if'])
        self.assertEqual(set(ci['nightly-failure']['needs']), {'nightly-gate', 'nightly-publish'})
        self.assertNotIn('pull_request', workflow('merge-load.yml').get(True, {}))
        conformance = workflow('conformance.yml')
        self.assertEqual(conformance['jobs']['re-run-conformance']['if'],
                         "inputs.rederive == true || github.event_name == 'workflow_dispatch'")
        self.assertIn('rederive', ci['conformance']['with'])

    def test_release_conformance_measures_and_publishes_in_one_run(self):
        # GITHUB_TOKEN starts this lane. GitHub fires no workflow_run for a run
        # that token created, so publication must not wait on one (it never ran).
        publisher = workflow('publish-conformance-release.yml')
        self.assertEqual(set(publisher[True]), {'workflow_dispatch'})
        self.assertEqual(publisher['permissions'], {'contents': 'read'})
        measure, publish = publisher['jobs']['measure'], publisher['jobs']['publish']
        self.assertEqual(measure['if'], "github.ref == 'refs/heads/main'")
        self.assertEqual(measure['uses'], './.github/workflows/conformance.yml')
        self.assertEqual(measure['with'], {'rederive': True, 'release_tag': '${{ inputs.release_tag }}'})
        self.assertNotIn('permissions', measure)
        self.assertEqual(publish['needs'], 'measure')
        self.assertNotIn('if', publish)  # a failed or skipped measurement publishes nothing
        download = next(s for s in publish['steps'] if 'download-artifact' in s.get('uses', ''))
        self.assertNotIn('run-id', download['with'])
        script = publish['steps'][-1]['run']
        self.assertLess(script.index('test "$TAG" = "$REQUESTED_TAG"'), script.index('gh release upload'))
        self.assertLess(script.index('gh release upload'), script.index('gh workflow run docs.yml'))
        # The reusable measurement has no lane of its own that skips publication.
        conformance = workflow('conformance.yml')
        self.assertEqual(set(conformance[True]), {'workflow_call'})
        self.assertNotIn('write', json.dumps(conformance['permissions']))
        dispatch = json.dumps(workflow('release.yml')['jobs']['conformance-report'])
        self.assertIn('gh workflow run publish-conformance-release.yml --ref main', dispatch)

    def test_browser_coverage_at_queue_and_nightly(self):
        ci = workflow('ci.yml')['jobs']
        for job in ['wasm', 'wasm-explorer']:
            self.assertEqual(ci[job]['needs'], ['pr-paths', 'classify'])
            self.assertIn('!cancelled()', ci[job]['if'])  # nightly selector is skipped
            key = 'ci_' + job.replace('-', '_')
            self.assertEqual(ci[job]['if'],
                             "${{ needs.classify.result == 'success' && "
                             "(!cancelled() && (github.event_name == 'merge_group' || "
                             "github.event_name == 'schedule' || "
                             "github.event_name == 'workflow_dispatch')) && "
                             f"needs.classify.outputs.{key} == 'true' }}}}")

    def test_shacl12_ratchet_runs_real_suite_and_positive_control(self):
        job = workflow('conformance.yml')['jobs']['shacl12-ratchet']
        self.assertNotIn('rederive', job.get('if', ''))
        self.assertNotIn('continue-on-error', json.dumps(job))
        steps = job['steps']
        commands = '\n'.join(step.get('run', '') for step in steps)
        for command in ['test', 'checkout', 'build', 'measure', 'check', 'control']:
            self.assertIn('just shacl12 ' + command, commands)
        suite = '${{ runner.temp }}/shacl12-suite'
        self.assertIn(f'just shacl12 checkout "{suite}"', commands)
        self.assertIn(f'just shacl12 measure "{suite}"', commands)
        self.assertIn('--previous-ref "$PREVIOUS_REF"', commands)
        check = next(step for step in steps if 'PREVIOUS_REF' in step.get('env', {}))
        self.assertIn('pull_request.base.sha', check['env']['PREVIOUS_REF'])
        self.assertIn('merge_group.base_sha', check['env']['PREVIOUS_REF'])
        artifact = next(step for step in steps if 'upload-artifact' in step.get('uses', ''))
        self.assertEqual(artifact['if'], 'always()')
        self.assertIn('target/shacl12-results.json', artifact['with']['path'])

    def test_path_specific_checks(self):
        for file, included, excluded in [
            ('python-bindings.yml', ['python/**', 'bindings/python/**'], ['src/**', 'Cargo.toml']),
            ('docs.yml', ['docs/**'], ['src/**', 'Cargo.toml']),
        ]:
            triggers = workflow(file).get('on', workflow(file).get(True))
            rules = triggers['pull_request']['paths']
            for item in included:
                self.assertIn(item, rules)
            for item in excluded:
                self.assertNotIn(item, rules)
        self.assertFalse(paths.wasm_changed(['src/query.rs', 'README.md']))
        for file in ['wasm/harness/src/lib.rs', 'wasm/explorer/Cargo.lock', 'Cargo.lock',
                     '.github/actions/wasm-explorer-smoke/action.yml', 'scripts/smoke-wasm.mjs']:
            self.assertTrue(paths.wasm_changed([file]), file)
        result = subprocess.run(['python3', str(ROOT / 'scripts/ci/pr-surfaces.py')],
                                env={'PATH': '/usr/bin:/bin'}, capture_output=True, text=True)
        self.assertEqual(result.stdout, 'wasm=true\n')  # missing evidence keeps coverage
        for error in [OSError('missing git'), subprocess.TimeoutExpired('git', 30),
                      UnicodeError('uncertain path encoding')]:
            with patch.dict(os.environ, {'PR_BASE': 'a' * 40, 'PR_HEAD': 'b' * 40}), \
                    patch.object(paths.subprocess, 'run', side_effect=error), \
                    patch('sys.stdout', new_callable=io.StringIO) as output:
                paths.main()
                self.assertEqual(output.getvalue(), 'wasm=true\n')


class Publication(unittest.TestCase):
    def setUp(self):
        self.env = {'GITHUB_SHA': 'a' * 40, 'GITHUB_REPOSITORY': 'example/repo',
                    'GITHUB_REF': 'refs/heads/main', 'GITHUB_EVENT_NAME': 'schedule',
                    'GITHUB_RUN_ID': '123', 'GATE_RESULT': 'success', 'GATE_SHA': 'a' * 40}

    def archive(self, root, sha=None):
        path = root / night.ASSET
        with tarfile.open(path, 'w:gz') as output:
            for name, data in [('quipu', b'fixture-cli'), ('quipu-server', b'fixture-server'),
                               ('LICENSE', b'fixture-license'), ('FEATURES.txt', b'experimental'),
                               ('SOURCE_SHA', (sha or self.env['GITHUB_SHA']).encode())]:
                member = tarfile.TarInfo('./' + name)
                member.size = len(data)
                output.addfile(member, io.BytesIO(data))
        root.joinpath(night.ASSET + '.sha256').write_text(
            hashlib.sha256(path.read_bytes()).hexdigest() + '  ' + night.ASSET + '\n')

    def test_each_non_green_state_and_missing_suite_refuses(self):
        needs = {name: {'result': 'success'} for name in night.SUITES}
        self.assertTrue(night.green(needs))
        for name in night.SUITES:
            for verdict in ['failure', 'skipped', 'cancelled', '', 'pending']:
                broken = copy.deepcopy(needs)
                broken[name]['result'] = verdict
                self.assertFalse(night.green(broken), (name, verdict))
            broken = copy.deepcopy(needs)
            del broken[name]
            self.assertFalse(night.green(broken))
        self.assertFalse(night.green({}))

    def test_wrong_event_branch_or_sha_never_calls_release(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(night, 'gh') as gh:
            root = Path(directory)
            self.archive(root)
            for field, value in [('GITHUB_EVENT_NAME', 'pull_request'),
                                 ('GITHUB_EVENT_NAME', 'workflow_dispatch'),
                                 ('GITHUB_REF', 'refs/heads/topic'), ('GATE_RESULT', 'skipped'),
                                 ('GATE_RESULT', 'failure'), ('GATE_SHA', 'b' * 40)]:
                with self.assertRaises(ValueError):
                    night.publish(root, {**self.env, field: value})
            self.archive(root, 'b' * 40)
            with self.assertRaises(ValueError):
                night.publish(root, self.env)
            self.archive(root)
            root.joinpath(night.ASSET).write_bytes(b'tampered')
            with self.assertRaises(ValueError):
                night.publish(root, self.env)
            gh.assert_not_called()

    def test_green_exact_package_creates_only_experimental_release(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(night, 'gh') as gh:
            root = Path(directory)
            self.archive(root)
            gh.side_effect = ['[]', '']
            night.publish(root, self.env)
            args = gh.call_args.args
            self.assertEqual(args[:3], ('release', 'create', 'nightly-123-' + 'a' * 40))
            self.assertIn('--prerelease', args)
            self.assertIn('--latest=false', args)
            self.assertEqual(args[args.index('--target') + 1], 'a' * 40)

    def test_existing_release_is_never_overwritten(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(night, 'gh') as gh:
            root = Path(directory)
            self.archive(root)
            gh.return_value = json.dumps([{'tag_name': 'nightly-123-' + 'a' * 40,
                                          'prerelease': False, 'target_commitish': 'b' * 40}])
            with self.assertRaises(ValueError):
                night.publish(root, self.env)
            self.assertEqual(gh.call_count, 1)

    def test_duplicate_trackers_refuse_a_third(self):
        with patch.object(night, 'gh') as gh:
            gh.return_value = json.dumps([{'number': number, 'title': night.TITLE, 'state': 'OPEN'}
                                         for number in [1, 2]])
            with self.assertRaises(ValueError):
                night.track({**self.env, 'NEEDS_JSON': '{}'})
            self.assertEqual(gh.call_count, 1)

    def test_one_tracker_created_or_updated_including_closed(self):
        for existing in [[], [{'number': 7, 'title': night.TITLE, 'state': 'OPEN'}],
                         [{'number': 7, 'title': night.TITLE, 'state': 'CLOSED'}]]:
            with patch.object(night, 'gh') as gh:
                gh.side_effect = [json.dumps(existing)] + [''] * 3
                night.track({**self.env, 'NEEDS_JSON': '{"nightly-gate":{"result":"failure"}}'})
                commands = [call.args[:2] for call in gh.call_args_list]
                self.assertEqual(('issue', 'create') in commands, not existing)
                self.assertEqual(('issue', 'edit') in commands, bool(existing))
                self.assertEqual(('issue', 'reopen') in commands,
                                 bool(existing and existing[0]['state'] == 'CLOSED'))


if __name__ == '__main__':
    unittest.main()
