"""Regenerate cold trial fixtures against the pinned server in the container.

Writes the raw explains and proposed TSV under CARGO_TARGET_DIR. Review before
replacing the committed fixture; this script never runs the Mako implementation.
"""
import json
import os
from itertools import product
from pathlib import Path
import socket
import subprocess
import tempfile

from bson import json_util
from integration import client, process, wait_ready


def branch_plan(stage):
    # Two contradictory branch bounds coalesce to one empty IXSCAN.
    return (stage['stage'] in ('OR', 'SORT_MERGE', 'EOF')
            or stage.get('indexBounds') == {'_id': []}) or any(
        branch_plan(child) for child in
        stage.get('inputStages', []) + ([stage['inputStage']] if 'inputStage' in stage else []))


def fixture(case, execution):
    shape, direction, skip, limit = case
    plans = execution['allPlansExecution']
    assert len(plans) == 2, plans
    winner = 0 if branch_plan(plans[0]['executionStages']) else 1
    plans = sorted(plans, key=lambda plan: not branch_plan(plan['executionStages']))
    columns = [shape, direction, skip, limit, winner]
    for plan in plans:
        root = plan['executionStages']
        columns.extend([root['works'], plan['nReturned'], plan['totalDocsExamined'],
                        root['isEOF'], plan['score']])
    return '\t'.join(map(str, columns))


def main():
    if not Path('/.dockerenv').exists() and not Path('/run/.containerenv').exists():
        raise SystemExit('Run in scripts/mongodb_container.sh')
    target = Path(os.environ['CARGO_TARGET_DIR'])
    paths = json.loads((target / 'mongo-tools/paths.json').read_text())
    with tempfile.TemporaryDirectory() as directory:
        with socket.socket() as reservation:
            reservation.bind(('127.0.0.1', 0))
            port = reservation.getsockname()[1]
        with process([paths['mongod'], '--dbpath', directory, '--port', str(port),
                      '--bind_ip', '127.0.0.1', '--nounixsocket'],
                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as reference:
            address = f'127.0.0.1:{port}'
            wait_ready(address, reference)
            rows, reports = [], []
            with client(address) as connection:
                db = connection.trial_fixture
                db.rows.insert_many([{'_id': n, 'value': 'before'} for n in range(1, 301)])
                for case in product(['dense', 'sparse', 'empty'], [0, 1, -1], [0, 7], [0, 1, 17, 150]):
                    shape, direction, skip, limit = case
                    intervals = {'dense': [(1, 151), (152, 301)],
                                 'sparse': [(250, 280), (290, 300)],
                                 'empty': [(350, 380), (390, 400)]}[shape]
                    union = {'$or': [{'_id': {'$gte': a, '$lt': b}} for a, b in intervals]}
                    command = {'find': 'rows', 'filter': {'$and': [union, {'_id': {'$lte': 300}}]}}
                    if direction:
                        command['sort'] = {'_id': direction}
                    if skip:
                        command['skip'] = skip
                    if limit:
                        command['limit'] = limit
                    explain = db.command({'explain': command, 'verbosity': 'allPlansExecution'})
                    rows.append(fixture(case, explain['executionStats']))
                    reports.append({'case': case, 'explain': explain})
            (target / 'reference_plan_trials.json').write_text(json_util.dumps(reports, indent=2))
            (target / 'trial_work.tsv').write_text(
                '# MongoDB 8.0.38: shape direction skip limit winner; per candidate works rows docs EOF score\n'
                + '\n'.join(rows) + '\n')
            print(len(rows), 'cold trial fixtures generated', flush=True)


if __name__ == '__main__':
    main()
