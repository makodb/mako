"""Plan-cache clearing uses ordinary session validation and activity tracking."""
from itertools import product

from bson import BSON, Binary, Int64

from aggregate_cases import compare
from bulk_write_cases import raw_command
from session_metadata_cases import a, fields, summary, uid


def observe(rows, reference):
    pass


def requests():
    for target, (field, values) in product(['rows', 'missing', 1], fields.items()):
        for number, value in enumerate(values):
            for attached in ([False] if field == 'lsid' else [False, True]):
                command = {'planCacheClear': target, 'query': {}}
                if attached:
                    command['lsid'] = {'id': a}
                command[field] = value
                yield [target, field, number, attached], command
    for extra, target, help_value in product([
            {'lsid': None}, {'lsid': {'id': a}}, {'lsid': {}},
            {'lsid': {'id': a}, 'txnNumber': None},
            {'lsid': {'id': a}, 'autocommit': None},
            {'lsid': {'id': a}, 'startTransaction': None},
            {'lsid': {'id': a}, 'txnNumber': Int64(1)},
            {'lsid': {'id': a}, 'txnNumber': Int64(1), 'autocommit': False},
            {'lsid': {'id': a}, 'txnNumber': Int64(1), 'autocommit': False,
             'startTransaction': True},
            {'lsid': {'id': a}, 'autocommit': True},
        ], ['rows', 'missing', 1], [False, True]):
        command = {'planCacheClear': target, 'query': {'$invalid': 1},
                   'help': help_value, **extra}
        yield ['phase', len(extra), target, help_value, BSON.encode(extra).hex()], command


def plan_cache_session_metadata(addresses, client):
    cases = list(requests())
    expected = None
    database = 'plan_cache_session_metadata'
    for address in reversed(addresses):
        assert raw_command(address, database, {'dropDatabase': 1})['ok']
        assert raw_command(address, database, {'insert': 'rows', 'documents': [{'_id': 1}]})['ok']
        actual, captures = [], []
        try:
            for label, command in cases:
                reply = raw_command(address, database, command)
                actual.append(summary(reply))
                captures.append({'case': label, 'command': BSON.encode(command).hex(),
                                 'reply': reply.raw.hex(), 'summary': actual[-1]})
            observe(captures, expected is None)
            compare(actual, expected, [label for label, _ in cases])
            expected = actual
        finally:
            raw_command(address, database, {'dropDatabase': 1})
    return len(cases)


def plan_cache_session_activity(addresses, client):
    bases = [{'planCacheClear': 'rows'}, {'planCacheClear': 'missing'},
             {'planCacheClear': 1}, {'planCacheClear': 'rows', 'query': {'$invalid': 1}}]
    variants = [{}, {'help': True}, {'readConcern': {'level': 'majority'}},
                {'writeConcern': {}}, {'maxTimeMS': -1},
                {'apiVersion': '1', 'apiStrict': True}]
    cases = list(product(bases, variants))
    expected = None
    database = 'plan_cache_session_activity'
    for address in reversed(addresses):
        assert raw_command(address, database, {'insert': 'rows', 'documents': [{'_id': 1}]})['ok']
        actual, captures = [], []
        try:
            for number, (base, extra) in enumerate(cases):
                sid = Binary((20000 + number).to_bytes(16, 'big'), 4)
                command = {**base, **extra, 'lsid': {'id': sid}}
                reply = raw_command(address, database, command)
                flushed = raw_command(address, 'admin', {'refreshLogicalSessionCacheNow': 1})
                assert flushed['ok'], dict(flushed)
                stored = raw_command(address, 'config', {
                    'find': 'system.sessions', 'filter': {'_id.id': sid}})
                rows = stored['cursor']['firstBatch']
                assert len(rows) <= 1
                if rows:
                    assert rows[0]['_id'].raw == BSON.encode({'id': sid, 'uid': uid})
                actual.append((summary(reply), bool(rows)))
                captures.append({'case': number, 'command': BSON.encode(command).hex(),
                                 'reply': reply.raw.hex(), 'stored': stored.raw.hex(),
                                 'summary': actual[-1]})
            observe(captures, expected is None)
            compare(actual, expected, cases)
            expected = actual
        finally:
            raw_command(address, database, {'dropDatabase': 1})
    return len(cases)
