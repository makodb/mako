"""Bulk multi-delete batches preserve prior commits and recheck yielded rows."""
from unittest.mock import patch
from bson import BSON
import delete_yield_cases as yielding
import delete_drain_cases as draining
from aggregate_cases import compare
from bulk_write_cases import raw_command, canonical


def observe(rows, reference):
    """Artifact runners retain raw requests, replies and surviving identifiers."""


def _run(addresses, client, check):
    expected = None
    for address in reversed(addresses):
        captures = []
        actual = []

        def outcome(db, command):
            request = {
                'bulkWrite': 1,
                'nsInfo': [{'ns': db.name + '.rows'}],
                'ordered': command.get('ordered', True),
                'ops': [{'delete': 0, 'filter': item['q'], 'multi': item['limit'] == 0}
                        for item in command['deletes']],
            }
            reply = raw_command(address, 'admin', request)
            errors = [(item['idx'], item['code']) for item in reply['cursor']['firstBatch']
                      if not item['ok']]
            result = {'n': reply['nDeleted'], 'errors': errors,
                      'remaining': [row['_id'] for row in db.rows.find({}, {'_id': 1}).sort('_id')]}
            captures.append({'case': len(captures), 'command': BSON.encode(request).hex(),
                             'reply': reply.raw.hex(), 'result': result})
            actual.append([canonical(reply), result])
            return result

        try:
            with patch.object(yielding, 'outcome', outcome), patch.object(draining, 'outcome', outcome):
                count = check([address], client)
        finally:
            observe(captures, expected is None)
        compare(actual, expected, list(range(count)))
        expected = actual
    return count


def bulk_multi_delete_memory(addresses, client):
    return _run(addresses, client, yielding.delete_yield_memory)


def bulk_multi_delete_byte_cap(addresses, client):
    return _run(addresses, client, yielding.delete_yield_byte_cap)


def bulk_multi_delete_prior_commits(addresses, client):
    return _run(addresses, client, yielding.delete_yield_prior_commits)


def bulk_multi_delete_timed_drains(addresses, client):
    return _run(addresses, client, draining.delete_timed_drains)
