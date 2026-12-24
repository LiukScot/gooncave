"""Replay GitHub's runner failures without starting a workflow."""
import json
import os
import runpy
import unittest
from unittest.mock import patch

import ios_retry


class RetryTests(unittest.TestCase):
    def setUp(self):
        self.jobs = [
            dict(id=1, name='iPhone app / Build the IPA', conclusion='cancelled',
                 labels=['macos-26'], runner_id=0, steps=[]),
            dict(id=2, name='iPhone app / Test the iPhone shell', conclusion='cancelled',
                 labels=['macos-26'], runner_id=0, steps=[]),
            dict(name='Frontend build, test', conclusion='success'),
        ]
        self.run = dict(run_attempt=1, conclusion='failure', head_sha='abc', pull_requests=[dict(number=7)])
        self.pr = dict(state='open', head=dict(sha='abc'))
        message = 'The job was not acquired by Runner of type hosted even after multiple attempts'
        self.responses = {
            'actions/runs/42/jobs?per_page=100': dict(jobs=self.jobs, total_count=len(self.jobs)),
            'actions/runs/42': self.run,
            'pulls/7': self.pr,
            'check-runs/1/annotations': [dict(annotation_level='failure', message=message)],
            'check-runs/2/annotations': [dict(annotation_level='failure', message=message)],
        }

    def check_retry(self, expected):
        def github(args):
            self.assertEqual(args[:2], ['gh', 'api'])
            return json.dumps(self.responses[args[2].removeprefix('repos/{owner}/{repo}/')])

        with patch.dict(os.environ, RUN_ID='42'), patch('subprocess.check_output', github), \
                patch('subprocess.run') as command:
            runpy.run_path(ios_retry.__file__, run_name='__main__')
        if expected:
            command.assert_called_once_with(['gh', 'run', 'rerun', '42', '--failed'], check=True)
        else:
            command.assert_not_called()

    def test_one_request_for_both_jobs_or_only_the_missing_shell_test(self):
        self.check_retry(True)
        self.jobs[0]['conclusion'] = 'success'
        self.check_retry(True)
        self.jobs[1]['conclusion'] = 'skipped'
        self.check_retry(False)

    def test_never_retry_code_failures_manual_cancellations_or_started_jobs(self):
        for change in (dict(conclusion='failure'), dict(steps=[dict(name='Checkout')]),
                       dict(runner_id=123), dict(labels=['macos-26-intel']), dict(name='Other')):
            with self.subTest(change=change), patch.dict(self.jobs[0], change):
                self.check_retry(False)
        self.responses['check-runs/2/annotations'][0]['message'] = 'Cancelled by user'
        self.check_retry(False)

    def test_never_rerun_an_unrelated_failure_or_an_incomplete_job_list(self):
        self.jobs[2]['conclusion'] = 'failure'
        self.check_retry(False)
        self.jobs.pop()
        self.check_retry(False)

    def test_ignore_a_retry_or_a_closed_or_superseded_pull_request(self):
        for change in (dict(run_attempt=2), dict(conclusion='cancelled'),
                       dict(pull_requests=[]), dict(head_sha='old')):
            with self.subTest(change=change), patch.dict(self.run, change):
                self.check_retry(False)
        self.pr['state'] = 'closed'
        self.check_retry(False)
