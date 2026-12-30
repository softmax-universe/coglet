#!/usr/bin/env python3
"""Summarize downloaded Actions run/jobs JSON; no dispatch or credentials needed.

Use GET actions/runs/ID and actions/runs/ID/jobs?per_page=100 (all pages).
Durations are observed occupancy, not rounded/billed minutes or CPU time.
Compare only equivalent successful qualification runs, including every attempt.
"""
import argparse
import json
from datetime import datetime
from pathlib import Path


def seconds(start, end):
    return (datetime.fromisoformat(end.replace('Z', '+00:00')) -
            datetime.fromisoformat(start.replace('Z', '+00:00'))).total_seconds()


def summarize(run, payload):
    jobs = payload['jobs']
    if payload.get('total_count', len(jobs)) != len(jobs):
        raise ValueError('jobs JSON is incomplete: fetch and combine all pages')
    if run['status'] != 'completed' or any(j['status'] != 'completed' for j in jobs):
        raise ValueError('only completed runs/jobs have final timing')
    if len({j['id'] for j in jobs}) != len(jobs):
        raise ValueError('duplicate job IDs')
    rows = []
    for job in jobs:
        duration = seconds(job['started_at'], job['completed_at'])
        if duration < 0:
            raise ValueError('negative job duration')
        steps = []
        for step in job.get('steps', []):
            if step.get('started_at') and step.get('completed_at'):
                steps.append({'name': step['name'], 'conclusion': step['conclusion'],
                              'seconds': seconds(step['started_at'], step['completed_at'])})
        rows.append({'name': job['name'], 'conclusion': job['conclusion'],
                     'seconds': duration, 'steps': steps})
    mac = [row for row in rows if row['name'].startswith('macos-')]
    return {'url': run['html_url'], 'sha': run['head_sha'],
            'attempt': run['run_attempt'], 'conclusion': run['conclusion'],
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
