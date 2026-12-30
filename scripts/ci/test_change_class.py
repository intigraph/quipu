#!/usr/bin/env python3
"""The declared change-class map and its classifier/gate (aegis-659).

Run directly, and from scripts/test_ci_fanout.py so the CI Pre-commit checks
job exercises it without a workflow edit.
"""
import importlib.util
import io
import itertools
import json
import os
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch
import yaml

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location('change_class', ROOT / 'scripts/ci/change-class.py')
cc = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(cc)

# Every ci.yml job is classified exactly once: in the map, nightly-only, or an
# aggregate/selector. A new job that is none of these fails here.
NIGHTLY = {'bundled-runtime', 'extended-features', 'build-full', 'load-test', 'query-perf', 'kani',
           'extended-correctness', 'nightly-wheels', 'nightly-merge-load', 'nightly-gate',
           'nightly-publish', 'nightly-failure'}
AGGREGATES = {'pr-paths', 'release-correctness', 'quipu-required', 'classify'}
# Required status contexts (branch protection) and the twin that reports each one
# when the change class bypasses its job (aegis-659 Phase 2).
TWINS = {'fmt': 'Format', 'clippy': 'Clippy (${{ matrix.name }})',
         'test': 'Test (${{ matrix.name }})', 'build': 'Build'}
AGGREGATES |= {job + '-bypass' for job in TWINS}
# Owns the required context `Test (shacl)`: passes only when both suites did, and
# reports the bypass itself, so that context needs no twin.
AGGREGATES.add('test-shacl-verdict')
SUITES = {'test-shacl': ('SHACL', ['python3 scripts/ci/pendant-merge-check.py --preflight',
              'cargo test --no-default-features --features shacl',
              'cargo test --no-default-features --features shacl --features ha-read-profile --lib ha_read::',
              'cargo test --no-default-features --features shacl --features ha-read-profile --lib read_authorization::',
              'cargo build --locked --features shacl --bin quipu',
              'python3 scripts/ci/pendant-merge-check.py']),
          'test-owl': ('OWL', ['cargo test --features shacl,owl'])}
CARGO_BUMP = '--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -3 +3 @@\n-version = "0.19.5"\n+version = "0.19.6"\n'


def workflow_jobs(stem):
    return yaml.safe_load((ROOT / '.github/workflows' / f'{stem}.yml').read_text())['jobs']


class MapContract(unittest.TestCase):
    def setUp(self):
        self.cmap = cc.load_map()

    def test_every_job_id_exists_in_its_workflow(self):
        for job in self.cmap['jobs']:
            stem, name = job.split(':', 1)
            self.assertIn(name, workflow_jobs(stem), job)

    def test_every_gating_ci_job_is_in_the_map(self):
        mapped = {j.split(':', 1)[1] for j in self.cmap['jobs'] if j.startswith('ci:')}
        unclassified = set(workflow_jobs('ci')) - mapped - NIGHTLY
        self.assertLessEqual(unclassified, AGGREGATES)
        self.assertFalse(mapped & (NIGHTLY | AGGREGATES))
        for name in NIGHTLY:
            self.assertIn("github.event_name == 'schedule'", workflow_jobs('ci')[name]['if'], name)

    def test_bypass_is_the_reasoned_complement_of_required(self):
        jobs = set(self.cmap['jobs'])
        self.assertEqual(self.cmap['classes']['full']['required'], 'all')
        self.assertEqual(self.cmap['classes']['full']['bypass'], {})
        for name, cls in self.cmap['classes'].items():
            if name == 'full':
                continue
            required = set(cls['required'])
            self.assertLessEqual(required, jobs, name)
            self.assertEqual(set(cls['bypass']), jobs - required, name)
            for job, reason in cls['bypass'].items():
                self.assertTrue(reason and reason.strip(), (name, job))
            self.assertIn('ci:check', required, name)  # pre-commit always runs

    def test_rule_classes_are_declared(self):
        for rule in self.cmap['rules']:
            self.assertIn(rule['class'], self.cmap['classes'])
        self.assertEqual(self.cmap['rules'][0]['class'], 'full')


class Classify(unittest.TestCase):
    def setUp(self):
        self.cmap = cc.load_map()

    def classes(self, paths, **kw):
        return cc.classify(self.cmap, paths, **kw)['classes']

    def test_sensitive_and_unmatched_paths_are_full(self):
        for path in ['src/lib.rs', 'crates/x/src/lib.rs', 'Cargo.toml', 'Cargo.lock',
                     'shapes/a.ttl', '.github/workflows/ci.yml', 'scripts/ci/change-class.py',
                     'ci/change-classes.yml', 'build.rs', 'flake.lock', 'justfile',
                     'scripts/anything.sh', 'skills/quipu/SKILL.md', 'src/README.md']:
            self.assertEqual(self.classes([path]), ['full'], path)

    def test_cheap_classes(self):
        self.assertEqual(self.classes(['docs/book/src/a.md', 'README.md']), ['docs'])
        self.assertEqual(self.classes(['CHANGELOG.md']), ['changelog'])
        self.assertEqual(self.classes(['tests/a.rs', 'test-fixtures/x.ttl']), ['test'])
        self.assertEqual(self.classes(['wasm/harness/src/lib.rs']), ['wasm'])

    def test_query_registry_alone_requires_native_pendant_controls(self):
        result = cc.classify(self.cmap, ['docs/knowledge/stored-queries.json'])
        self.assertIn('ci:repository-pendant-source', result['required'])
        self.assertNotIn('ci:repository-pendant-source', result['bypassed'])

    def test_any_full_path_makes_the_diff_full(self):
        result = cc.classify(self.cmap, ['README.md', 'src/lib.rs'])
        self.assertTrue(result['full'])
        self.assertEqual(result['required'], self.cmap['jobs'])
        self.assertEqual(result['bypassed'], [])

    def test_multi_class_is_the_union(self):
        result = cc.classify(self.cmap, ['tests/a.rs', 'docs/a.md'])
        self.assertEqual(result['classes'], ['docs', 'test'])
        want = set(self.cmap['classes']['docs']['required']) | set(self.cmap['classes']['test']['required'])
        self.assertEqual(set(result['required']), want)

    def test_empty_diff_is_full(self):
        self.assertEqual(self.classes([]), ['full'])
        self.assertEqual(self.classes(['']), ['full'])

    def test_release_needs_branch_paths_and_version_only_manifests(self):
        paths = ['CHANGELOG.md', 'Cargo.toml', 'Cargo.lock']
        ref = 'release-plz-2026-11-26T17-26-44Z'
        self.assertEqual(self.classes(paths, head_ref=ref, manifest_diff=CARGO_BUMP), ['release'])
        self.assertEqual(self.classes(paths, head_ref='feature', manifest_diff=CARGO_BUMP), ['full'])
        self.assertEqual(self.classes(paths + ['src/lib.rs'], head_ref=ref, manifest_diff=CARGO_BUMP),
                         ['full'])
        self.assertEqual(self.classes(paths, head_ref=ref, manifest_diff=None), ['full'])
        for bad in ['-tokio = "1.40.0"\n+tokio = "1.41.0"\n',
                    '-version = "1.0.0"\n+version = "1.0.1"\n-checksum = "aa"\n+checksum = "bb"\n',
                    '+version = "1.0.1"\n',
                    '-serde = { version = "1.0.1" }\n+serde = { version = "1.0.2" }\n']:
            self.assertEqual(self.classes(paths, head_ref=ref, manifest_diff=bad), ['full'], bad)
        inline = '-quipu-ai = { path = "../..", version = "0.19.5" }\n' \
                 '+quipu-ai = { path = "../..", version = "0.19.6" }\n'
        self.assertEqual(self.classes(paths, head_ref=ref, manifest_diff=inline), ['release'])
        # A changelog-only release-plz PR is still release, not merely changelog.
        self.assertEqual(self.classes(['CHANGELOG.md'], head_ref=ref, manifest_diff=''), ['release'])


class Events(unittest.TestCase):
    def test_each_event_defers_only_what_the_other_event_runs(self):
        cmap = cc.load_map()
        full = cc.classify(cmap, ['src/lib.rs'])
        pr = cc.for_event(cmap, full, 'pull_request')['required']
        queue = cc.for_event(cmap, full, 'merge_group')['required']
        self.assertNotIn('ci:wasm', pr)
        self.assertIn('ci:wasm', queue)
        self.assertNotIn('ci:lint-markdown', queue)
        self.assertIn('ci:lint-markdown', pr)
        self.assertEqual(set(pr) | set(queue), set(cmap['jobs']))
        push = cc.for_event(cmap, full, 'push')['required']
        # Push defers exactly what its jobs' own conditions skip on push.
        self.assertEqual(set(full['required']) - set(push),
                         {'ci:wasm', 'ci:wasm-explorer', 'ci:lint-markdown'})
        self.assertEqual(cc.for_event(cmap, full, 'schedule'), full)

    def test_deferred_ids_match_the_workflow_conditions(self):
        ci = workflow_jobs('ci')
        for job in ['wasm', 'wasm-explorer']:
            self.assertIn("github.event_name == 'merge_group'", ci[job]['if'])
            self.assertNotIn('pull_request', ci[job]['if'])
        self.assertIn('merge_group', ci['lint-markdown']['if'])


class Evidence(unittest.TestCase):
    def run_main(self, argv, env=None):
        # CI event/ref inputs belong to each test, never the hosting runner.
        inputs = {name: '' for name in
                  ('GITHUB_EVENT_NAME', 'PR_BASE', 'PR_HEAD', 'PR_HEAD_REF', 'NEEDS_JSON')}
        inputs.update(env or {})
        with patch.dict(os.environ, inputs, clear=False), \
                patch('sys.stdout', new_callable=io.StringIO) as out:
            code = cc.main(argv)
        return code, out.getvalue()

    def test_missing_or_bad_shas_are_full(self):
        for base, head in [('', ''), ('main', 'HEAD'), ('a' * 40, '')]:
            _, out = self.run_main(['--base', base, '--head', head, '--json'])
            self.assertTrue(json.loads(out)['full'], (base, head))

    def test_queue_release_is_fast_only_with_version_only_evidence(self):
        for paths, diff, expected in [
            (['CHANGELOG.md', 'Cargo.toml'], CARGO_BUMP, ['release']),
            (['CHANGELOG.md', 'Cargo.toml', 'src/lib.rs'], CARGO_BUMP, ['full']),
            (['Cargo.toml'], '+tokio = "1"', ['full']),
        ]:
            with patch.object(cc, 'diff_evidence', return_value=(paths, diff)):
                _, out = self.run_main(['--base', 'a' * 40, '--head', 'b' * 40, '--json'],
                                       {'GITHUB_EVENT_NAME': 'merge_group'})
            result = json.loads(out)
            self.assertEqual(result['classes'], expected)
            if expected == ['release']:
                self.assertEqual(set(result['required']), {'ci:build', 'ci:test', 'ci:test-shacl', 'ci:test-owl', 'ci:check'})

    def test_git_errors_are_full(self):
        for error in [OSError('missing git'), subprocess.TimeoutExpired('git', 30),
                      UnicodeError('uncertain path encoding')]:
            with patch.object(cc.subprocess, 'run', side_effect=error):
                _, out = self.run_main(['--base', 'a' * 40, '--head', 'b' * 40, '--json'])
            self.assertTrue(json.loads(out)['full'], error)

    def test_unreadable_map_gates_everything(self):
        with patch.object(cc, 'load_map', side_effect=OSError('gone')):
            _, out = self.run_main(['--paths', 'README.md'])
        self.assertIn('full=true\n', out)
        self.assertIn('required=all\n', out)

    def test_github_output_lines(self):
        _, out = self.run_main(['--paths', 'docs/a.md'])
        self.assertIn('classes=docs\n', out)
        self.assertIn('ci_lint_markdown=true\n', out)
        self.assertIn('ci_test=false\n', out)
        self.assertIn('nix_build=false\n', out)

    def test_github_output_uses_event_environment_and_explicit_override(self):
        for event, lint in [('pull_request', 'true'), ('merge_group', 'false'),
                            ('push', 'false')]:
            with self.subTest(event=event):
                _, out = self.run_main(['--paths', 'docs/a.md'],
                                       {'GITHUB_EVENT_NAME': event})
                self.assertIn('ci_lint_markdown=' + lint + '\n', out)
                self.assertIn('ci_check=true\n', out)
        _, out = self.run_main(['--event', 'pull_request', '--paths', 'docs/a.md'],
                               {'GITHUB_EVENT_NAME': 'merge_group'})
        self.assertIn('ci_lint_markdown=true\n', out)

    def test_real_git_diff(self):
        head = subprocess.run(['git', 'rev-parse', 'HEAD'], cwd=ROOT, capture_output=True, text=True)
        if head.returncode != 0:
            self.skipTest('no git checkout')
        sha = head.stdout.strip()
        _, out = self.run_main(['--base', sha, '--head', sha, '--json'])
        self.assertTrue(json.loads(out)['full'])  # identical refs: empty diff is no free pass


class Gate(unittest.TestCase):
    def needs(self, **results):
        return {name.replace('_', '-'): {'result': r, 'outputs': {}} for name, r in results.items()}

    def test_skipped_and_not_required_is_fine(self):
        needs = self.needs(check='success', test='skipped', wasm='skipped')
        self.assertEqual(cc.gate(needs, 'ci', ['ci:check', 'nix:build']), [])

    def test_skipped_but_required_refuses(self):
        refusals = cc.gate(self.needs(check='success', test='skipped'), 'ci', ['ci:check', 'ci:test'])
        self.assertEqual(len(refusals), 1)
        self.assertIn('test: skipped', refusals[0])

    def test_failure_refuses_even_when_not_required(self):
        refusals = cc.gate(self.needs(check='success', test='failure'), 'ci', ['ci:check'])
        self.assertEqual(len(refusals), 1)
        self.assertIn('did not succeed', refusals[0])
        self.assertTrue(cc.gate(self.needs(check='cancelled'), 'ci', []))

    def test_all_means_every_need(self):
        self.assertTrue(cc.gate(self.needs(check='success', test='skipped'), 'ci', ['all']))
        self.assertEqual(cc.gate(self.needs(check='success'), 'ci', ['all']), [])

    def test_required_job_absent_from_needs_refuses(self):
        self.assertTrue(cc.gate(self.needs(check='success'), 'ci', ['ci:check', 'ci:build']))

    def test_missing_required_set_refuses(self):
        refusals = cc.gate(self.needs(check='success'), 'ci', [])
        self.assertEqual(refusals, ['no required set: the change classification is missing'])

    def test_classifier_that_did_not_succeed_refuses(self):
        for result in ['failure', 'cancelled', 'skipped']:
            needs = self.needs(classify=result, check='success', test='skipped')
            refusals = cc.gate(needs, 'ci', ['ci:check'])
            self.assertEqual(len(refusals), 1, result)
            self.assertIn('classify: ' + result, refusals[0])
        ok = self.needs(classify='success', check='success', test='skipped')
        self.assertEqual(cc.gate(ok, 'ci', ['ci:check']), [])
        self.assertEqual(cc.gate(ok, 'ci', ['all']), ['test: skipped (required by the change class)'])

    def test_no_required_job_can_fail_outside_release_correctness(self):
        """Review eph-review-06c7be: the protected aggregate must see every
        job the class requires, for every class and event (no fail-open)."""
        cmap = cc.load_map()
        needs = workflow_jobs('ci')['release-correctness']['needs']
        mapped = [j.split(':', 1)[1] for j in cmap['jobs'] if j.startswith('ci:')]
        self.assertEqual(set(needs), {'classify', *mapped})
        for name, paths in [('docs', ['docs/a.md']), ('changelog', ['CHANGELOG.md']),
                            ('test', ['tests/a.rs']), ('wasm', ['wasm/x/src/lib.rs']),
                            ('full', ['src/lib.rs'])]:
            for event in ['pull_request', 'merge_group', 'push']:
                result = cc.for_event(cmap, cc.classify(cmap, paths), event)
                required = [j for j in result['required'] if j.startswith('ci:')]
                for job in required:
                    short = job.split(':', 1)[1]
                    for bad in ['failure', 'cancelled', 'skipped']:
                        state = {n: {'result': 'success'} for n in needs}
                        state[short] = {'result': bad}
                        self.assertTrue(cc.gate(state, 'ci', result['required']),
                                        (name, event, job, bad))

    def test_cli_gate(self):
        env = {'NEEDS_JSON': json.dumps(self.needs(check='success', test='skipped'))}
        code, _ = Evidence.run_main(self, ['gate', '--workflow', 'ci', '--required', 'ci:check'], env)
        self.assertEqual(code, 0)
        code, out = Evidence.run_main(self, ['gate', '--workflow', 'ci', '--required', 'all'], env)
        self.assertEqual(code, 1)
        self.assertIn('refused: test', out)
        code, _ = Evidence.run_main(self, ['gate', '--workflow', 'ci', '--required', 'all'],
                                    {'NEEDS_JSON': 'not json'})
        self.assertEqual(code, 1)


class Wiring(unittest.TestCase):
    """ci.yml consumes the map: every mapped job gates on `classify` (aegis-659)."""

    def setUp(self):
        self.cmap = cc.load_map()
        self.ci = workflow_jobs('ci')

    def test_every_mapped_ci_job_needs_classify_and_its_own_output(self):
        outputs = self.ci['classify']['outputs']
        for job in self.cmap['jobs']:
            stem, name = job.split(':', 1)
            if stem != 'ci':
                continue
            spec = self.ci[name]
            needs = spec['needs'] if isinstance(spec['needs'], list) else [spec['needs']]
            self.assertIn('classify', needs, name)
            key = cc.output_key(job)
            self.assertIn(key, outputs, name)
            self.assertTrue(spec['if'].startswith("${{ needs.classify.result == 'success' && "), name)
            self.assertTrue(spec['if'].endswith(f"needs.classify.outputs.{key} == 'true' }}}}"), name)

    def test_classify_runs_for_every_event_and_falls_back_to_full(self):
        spec = self.ci['classify']
        self.assertNotIn('if', spec)
        self.assertNotIn('needs', spec)
        env = json.dumps(spec['steps'])
        for value in ['github.event.pull_request.base.sha', 'github.event.merge_group.base_sha',
                      'github.event.merge_group.head_sha', 'scripts/ci/change-class.py']:
            self.assertIn(value, env)
        for name in ['classes', 'full', 'required']:
            self.assertIn(name, spec['outputs'])

    def test_each_required_context_has_a_bypass_twin_with_its_exact_name(self):
        for job, title in TWINS.items():
            real, twin = self.ci[job], self.ci[job + '-bypass']
            self.assertEqual(real['name'], title)
            self.assertEqual(twin['name'], title)
            self.assertEqual(twin['needs'], 'classify')
            key = cc.output_key('ci:' + job)
            self.assertIn(f"needs.classify.outputs.{key} == 'false'", twin['if'])
            self.assertIn("needs.classify.result == 'success'", twin['if'])
            self.assertIn('!github.event.pull_request.draft', twin['if'])
            real_matrix = [e['name'] for e in real.get('strategy', {}).get('matrix', {}).get('include', [])]
            twin_matrix = [e['name'] for e in twin.get('strategy', {}).get('matrix', {}).get('include', [])]
            self.assertEqual(twin_matrix, real_matrix, job)
            self.assertNotIn('uses: actions/checkout', json.dumps(twin['steps']))  # no work, no source

    def test_release_correctness_is_the_class_gate(self):
        spec = self.ci['release-correctness']
        self.assertEqual(spec['needs'][0], 'classify')
        run = json.dumps(spec['steps'])
        self.assertIn('change-class.py gate --workflow ci --required', run)
        self.assertNotIn('--within-needs', run)
        self.assertIn('needs.classify.outputs.required', run)
        self.assertIn('always()', spec['if'])  # runs to refuse when a need skipped or failed


class ShaclContext(unittest.TestCase):
    """`Test (shacl)` is required by name for merges and deployments, and some
    consumers accept a skipped check. It must refuse unless both suites passed."""

    def setUp(self):
        self.cmap = cc.load_map()
        self.ci = workflow_jobs('ci')
        self.verdict = self.ci['test-shacl-verdict']

    def test_verdict_truth_table(self):
        """Execute the workflow's own script over every result it can be handed."""
        passing = {('true', 'success'), ('false', 'skipped')}
        results = ['success', 'failure', 'cancelled', 'skipped', '']
        suite = list(itertools.product(['true', 'false', ''], results))
        cases = list(itertools.product(results, suite, suite))
        step, = self.verdict['steps']
        names = ['CLASSIFY', 'SHACL_REQUIRED', 'SHACL_RESULT', 'OWL_REQUIRED', 'OWL_RESULT']
        self.assertEqual(set(step['env']), set(names))
        # One shell, a subshell per case: a process per case takes too long.
        loop = ("while IFS=, read -r %s end; do\n(\n%s\n) >/dev/null 2>&1\necho $?\ndone"
                % (' '.join(names), step['run']))
        rows = ''.join(','.join([c, *sh, *owl, 'end']) + '\n' for c, sh, owl in cases)
        out = subprocess.run(['bash', '-c', loop], input=rows, env={'PATH': os.environ['PATH']},
                             capture_output=True, text=True, check=True).stdout.split()
        self.assertEqual(len(out), len(cases))
        for case, code in zip(cases, out):
            classify, shacl, owl = case
            want = classify == 'success' and shacl in passing and owl in passing
            self.assertEqual(code == '0', want, case)
        self.assertEqual(out.count('0'), 4)

    def test_verdict_reads_both_suites_and_is_never_skipped_by_a_failure(self):
        self.assertEqual(self.verdict['name'], 'Test (shacl)')
        self.assertEqual(self.verdict['needs'], ['classify', *SUITES])
        self.assertEqual(self.verdict['if'], self.ci['release-correctness']['if'])
        step, = self.verdict['steps']
        for item in [self.verdict, step, *(self.ci[job] for job in SUITES)]:
            self.assertNotIn('continue-on-error', item)
        env = {'CLASSIFY': '${{ needs.classify.result }}'}
        for job, (prefix, _) in SUITES.items():
            env[prefix + '_REQUIRED'] = '${{ needs.classify.outputs.%s }}' % cc.output_key('ci:' + job)
            env[prefix + '_RESULT'] = '${{ needs.%s.result }}' % job
        self.assertEqual(step['env'], env)

    def test_only_the_verdict_can_report_the_context(self):
        owners = []
        for job, spec in self.ci.items():
            name = spec.get('name', job)
            legs = spec.get('strategy', {}).get('matrix', {}).get('include', [{}])
            owners += [job for leg in legs
                       if name.replace('${{ matrix.name }}', str(leg.get('name'))) == 'Test (shacl)']
        self.assertEqual(owners, ['test-shacl-verdict'])

    def test_each_suite_runs_its_whole_configuration_on_its_own_runner(self):
        for job, (_, commands) in SUITES.items():
            steps = self.ci[job]['steps']
            ran = [line.strip() for s in steps for line in s.get('run', '').splitlines()]
            self.assertEqual(ran, commands, job)
            for step in steps:
                self.assertNotIn('if', step, job)
            self.assertEqual(self.ci[job]['needs'], 'classify')
            self.assertIn(job, self.ci['release-correctness']['needs'])
        for cls in self.cmap['classes']:
            wanted = set(cc.required_for(self.cmap, cls))
            self.assertEqual(len({'ci:' + job in wanted for job in ['test', *SUITES]}), 1, cls)


class Lane(unittest.TestCase):
    def setUp(self):
        self.cmap = cc.load_map()
        self.prefixes = cc.check_name_prefixes(self.cmap)

    def test_prefixes_are_the_displayed_check_names(self):
        self.assertEqual(self.prefixes['ci:test'], 'Test')
        self.assertEqual(self.prefixes['ci:fmt'], 'Format')
        self.assertEqual(self.prefixes['ci:lint-markdown'], 'Markdown lint')

    def test_docs_pr_skips_are_green_but_required_skips_are_not(self):
        docs = cc.classify(self.cmap, ['docs/a.md'])
        checks = {'Test (default)': 'skipped', 'Wasm (browser harness)': 'skipped',
                  'Pre-commit checks': 'success', 'Markdown lint': 'success'}
        self.assertEqual(cc.lane_skipped_is_green(checks, docs, self.prefixes), [])
        checks['Markdown lint'] = 'skipped'
        self.assertEqual(cc.lane_skipped_is_green(checks, docs, self.prefixes),
                         ['Markdown lint: skipped'])

    def test_full_unknown_and_failed_checks_block(self):
        full = cc.classify(self.cmap, ['src/lib.rs'])
        docs = cc.classify(self.cmap, ['docs/a.md'])
        self.assertTrue(cc.lane_skipped_is_green({'Test (default)': 'skipped'}, full, self.prefixes))
        self.assertTrue(cc.lane_skipped_is_green({'Some new check': 'skipped'}, docs, self.prefixes))
        self.assertTrue(cc.lane_skipped_is_green({'Test (default)': 'failure'}, docs, self.prefixes))


if __name__ == '__main__':
    unittest.main()
