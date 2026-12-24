"""Retry a PR's first CI run only when GitHub could not assign its iPhone jobs."""
import json
import os
import subprocess

IPHONE = {'iPhone app / Build the IPA', 'iPhone app / Test the iPhone shell'}
NO_RUNNER = 'The job was not acquired by Runner of type hosted even after multiple attempts'


def api(path):
    return json.loads(subprocess.check_output(['gh', 'api', f'repos/{{owner}}/{{repo}}/{path}']))


def retry(run_id):
    path = f'actions/runs/{run_id}'
    result = api(f'{path}/jobs?per_page=100')
    if len(result['jobs']) != result['total_count']:
        return
    failed = [job for job in result['jobs'] if job['conclusion'] not in ('success', 'skipped')]
    if not failed:
        return
    for job in failed:
        if (job['name'] not in IPHONE or job['conclusion'] != 'cancelled'
                or job['labels'] != ['macos-26'] or job['runner_id'] != 0 or job['steps']):
            return
        annotations = api(f"check-runs/{job['id']}/annotations")
        if not any(a['annotation_level'] == 'failure' and a['message'] == NO_RUNNER for a in annotations):
            return

    run = api(path)
    if (run['run_attempt'] != 1 or run['conclusion'] != 'failure'
            or len(run['pull_requests']) != 1):
        return
    pr = api(f"pulls/{run['pull_requests'][0]['number']}")
    if pr['state'] != 'open' or pr['head']['sha'] != run['head_sha']:
        return

    print('Retrying on Intel:', ', '.join(job['name'] for job in failed))
    subprocess.run(['gh', 'run', 'rerun', str(run_id), '--failed'], check=True)


if __name__ == '__main__':
    retry(int(os.environ['RUN_ID']))
