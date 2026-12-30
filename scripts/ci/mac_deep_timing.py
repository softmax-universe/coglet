"""Summarize downloaded Actions run/jobs JSON; no dispatch or credentials needed.

Use GET actions/runs/ID and actions/runs/ID/jobs?filter=all&per_page=100.
Without filter=all the endpoint returns only the latest attempt. Combine pages:
jq -s '{total_count: .[0].total_count, jobs: (map(.jobs) | add)}' page*.json
A rerun lists jobs it did not execute again, under new IDs with the original
runner and times; these name the attempt in reused_from_attempt and count once.
Durations are observed occupancy, not rounded/billed minutes or CPU time.
Wall time runs from creation to the last update, including gaps between attempts.
Compare only equivalent successful qualification runs, including every attempt.
"""
import argparse
import json
from datetime import datetime
from pathlib import Path


def seconds(start, end):
    return (datetime.fromisoformat(end) -
            datetime.fromisoformat(start)).total_seconds()


def summarize(run, payload):
    jobs = payload['jobs']
    if payload.get('total_count', len(jobs)) != len(jobs):
        raise ValueError('jobs JSON is incomplete: fetch and combine all pages')
    if run['status'] != 'completed' or any(j['status'] != 'completed' for j in jobs):
        raise ValueError('only completed runs/jobs have final timing')
    if len({j['id'] for j in jobs}) != len(jobs):
        raise ValueError('duplicate job IDs')
    attempts = sorted({j['run_attempt'] for j in jobs})
    if attempts != list(range(1, run['run_attempt'] + 1)):
        raise ValueError('jobs JSON lacks attempts: fetch with filter=all')
    rows, executed = [], {}
    for job in sorted(jobs, key=lambda j: j['run_attempt']):
        execution = (job['name'], job.get('runner_id'), job['started_at'],
                     job['completed_at'])
        first = executed.setdefault(execution, job['run_attempt'])
        # GitHub can stamp a skipped job as completed before it started.
        duration = (0 if job['conclusion'] == 'skipped'
                    else seconds(job['started_at'], job['completed_at']))
        if duration < 0:
            raise ValueError('negative job duration')
        steps = []
        for step in job.get('steps', []):
            if step.get('started_at') and step.get('completed_at'):
                steps.append({'name': step['name'], 'conclusion': step['conclusion'],
                              'seconds': seconds(step['started_at'], step['completed_at'])})
        rows.append({'id': job['id'], 'name': job['name'],
                     'attempt': job['run_attempt'],
                     'reused_from_attempt': None if first == job['run_attempt'] else first,
                     'conclusion': job['conclusion'],
                     'seconds': duration, 'steps': steps})
    mac = [row for row in rows if row['name'].startswith('macos-')
           and row['reused_from_attempt'] is None]
    return {'url': run['html_url'], 'sha': run['head_sha'],
            'attempt': run['run_attempt'], 'attempts_included': attempts,
            'conclusion': run['conclusion'],
            'wall_seconds': seconds(run['created_at'], run['updated_at']),
            'mac_runner_minutes': sum(row['seconds'] for row in mac) / 60,
            'longest_mac_job_seconds': max((row['seconds'] for row in mac), default=0),
            'jobs': rows}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('run', type=Path)
    parser.add_argument('jobs', type=Path)
    args = parser.parse_args()
    print(json.dumps(summarize(json.loads(args.run.read_text()),
                               json.loads(args.jobs.read_text())), indent=2))


if __name__ == '__main__':
    main()
