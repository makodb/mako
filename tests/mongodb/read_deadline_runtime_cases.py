"""Read deadlines expire during execution and persist across cursor batches."""
from concurrent.futures import ThreadPoolExecutor
from itertools import product
from time import monotonic, sleep
from bson import BSON, Decimal128
from bulk_write_cases import canonical, raw_command
from read_deadline_cases import time_values
from session_interrupt_cases import expensive_filter


def observe(rows, reference):
    """Runners preserve request/reply BSON and timeout rescue observations."""


def run(address, database, command, captures, label, bounded=False):
    started = monotonic()
    completed = True
    if bounded:
        with ThreadPoolExecutor(max_workers=1) as executor:
            pending = executor.submit(raw_command, address, database, command)
            while not pending.done() and monotonic() - started < 3:
                sleep(.01)
            completed = pending.done()
            if not completed:
                active = raw_command(address, 'admin', {'currentOp': 1,
                                     'command.comment': command['comment']})
                for operation in active['inprog']:
                    raw_command(address, 'admin', {'killOp': 1, 'op': operation['opid']})
            reply = pending.result(timeout=30)
    else:
        reply = raw_command(address, database, command)
    captures.append({'case': label, 'database': database, 'command': BSON.encode(command).hex(),
                     'reply': reply.raw.hex(), 'elapsed': monotonic() - started,
                     'completed_without_rescue': completed})
    assert completed, ('processing deadline did not interrupt the operation', label, dict(reply))
    return reply


def read_deadline_execution(addresses, client):
    expected = None
    database = 'read_deadline_execution'
    for address in reversed(addresses):
        captured, actual = [], []
        try:
            raw_command(address, database, {'dropDatabase': 1})
            assert raw_command(address, database, {'insert': 'rows', 'documents': [
                {'_id': i, 'n': i, 'work': 5_000_000} for i in range(3)]})['ok']
            assert raw_command(address, database, {'createIndexes': 'rows', 'indexes': [
                {'key': {'n': 1}, 'name': 'n_idx'}]})['ok']
            for kind, hint in product(['find', 'aggregate', 'count', 'distinct'], [None, '_id_', 'n_idx']):
                query = expensive_filter()
                command = {
                    'find': {'find': 'rows', 'filter': query},
                    'aggregate': {'aggregate': 'rows', 'pipeline': [{'$match': query}], 'cursor': {}},
                    'count': {'count': 'rows', 'query': query},
                    'distinct': {'distinct': 'rows', 'key': 'n', 'query': query},
                }[kind]
                if hint is not None:
                    command['hint'] = hint
                command.update(maxTimeMS=100, comment='read-deadline-execution')
                reply = run(address, database, command, captured, [kind, hint], bounded=True)
                assert reply.get('code') == 50, (kind, hint, dict(reply))
                actual.append(canonical(reply))
                assert raw_command(address, database, {'count': 'rows'})['n'] == 3
        finally:
            raw_command(address, database, {'dropDatabase': 1})
            observe(captured, expected is None)
        if expected is not None:
            assert actual == expected, [(i, a, b) for i, (a, b) in enumerate(zip(actual, expected)) if a != b]
        expected = actual
    return len(actual)


def read_deadline_batches(addresses, client):
    expected = None
    database = 'read_deadline_batches'
    for address in reversed(addresses):
        captured, actual = [], []
        try:
            for kind, first_size, expensive in product(['find', 'aggregate'], [0, 1], [False, True]):
                raw_command(address, database, {'dropDatabase': 1})
                assert raw_command(address, database, {'insert': 'rows', 'documents': [
                    {'_id': i, 'work': 5_000_000 if expensive and i else 0} for i in range(3)]})['ok']
                reduce = expensive_filter()['$expr']['$eq'][0]
                query = {'$expr': {'$gte': [reduce, 0]}}
                if kind == 'find':
                    command = {'find': 'rows', 'filter': query, 'projection': {'_id': 1},
                               'batchSize': first_size, 'hint': '_id_'}
                else:
                    command = {'aggregate': 'rows', 'pipeline': [{'$match': query}, {'$project': {'_id': 1}}],
                               'cursor': {'batchSize': first_size}, 'hint': '_id_'}
                command.update(maxTimeMS=100, comment='read-deadline-batches')
                first = run(address, database, command, captured, [kind, first_size, expensive, 'first'], bounded=True)
                assert first['ok'] and first['cursor']['id'], dict(first)
                cursor = first['cursor']['id']
                history = [canonical(first)]
                expired = False
                for step in range(5):
                    # Every idle interval is longer than the complete processing budget.
                    sleep(.2)
                    more = {'getMore': cursor, 'collection': 'rows', 'batchSize': 1,
                            'comment': 'read-deadline-batches'}
                    reply = run(address, database, more, captured, [kind, first_size, expensive, step], bounded=True)
                    history.append(canonical(reply))
                    if not reply['ok']:
                        assert expensive and reply['code'] == 50, dict(reply)
                        expired = True
                        missing = run(address, database, more, captured, [kind, first_size, expensive, 'removed'])
                        assert missing['code'] == 43
                        break
                    cursor = reply['cursor']['id']
                    if not cursor:
                        break
                assert expired == expensive
                assert expired or not cursor
                actual.append(history)
        finally:
            raw_command(address, database, {'dropDatabase': 1})
            observe(captured, expected is None)
        if expected is not None:
            assert actual == expected, [(i, a, b) for i, (a, b) in enumerate(zip(actual, expected)) if a != b]
        expected = actual
    return len(actual)


def read_deadline_continuations(addresses, client):
    expected = None
    database = 'read_deadline_continuations'
    for address in reversed(addresses):
        captured, actual = [], []
        try:
            raw_command(address, database, {'dropDatabase': 1})
            assert raw_command(address, database, {'insert': 'rows', 'documents': [{'_id': i} for i in range(3)]})['ok']
            for kind, number in product(['find', 'aggregate'], range(len(time_values()))):
                opening = ({'find': 'rows', 'batchSize': 0} if kind == 'find' else
                           {'aggregate': 'rows', 'pipeline': [], 'cursor': {'batchSize': 0}})
                opening['maxTimeMS'] = 60_000
                opening['hint'] = '_id_'
                first = run(address, database, opening, captured, [kind, number, 'open'])
                assert first['ok'] and first['cursor']['id']
                cursor = first['cursor']['id']
                more = {'getMore': cursor, 'collection': 'rows', 'maxTimeMS': time_values()[number]}
                rejected = run(address, database, more, captured, [kind, number, 'rejected'])
                assert not rejected['ok'], dict(rejected)
                resumed = run(address, database, {'getMore': cursor, 'collection': 'rows'}, captured, [kind, number, 'resumed'])
                assert resumed['ok'] and len(resumed['cursor']['nextBatch']) == 3
                actual.append([canonical(rejected), canonical(resumed)])
        finally:
            raw_command(address, database, {'dropDatabase': 1})
            observe(captured, expected is None)
        if expected is not None:
            assert actual == expected
        expected = actual
    return len(actual)


def read_deadline_database_listing(addresses, client):
    expected = None
    database = 'read_deadline_listing'
    for address in reversed(addresses):
        captured, actual = [], []
        try:
            raw_command(address, database, {'dropDatabase': 1})
            assert raw_command(address, database, {'create': 'rows'})['ok']
            command = {'listDatabases': 1, 'nameOnly': True, 'filter': {'name': database},
                       'maxTimeMS': Decimal128('60001.5'), 'comment': 'read-deadline-listing'}
            accepted = run(address, 'admin', command, captured, 'decimal parser')
            assert accepted['ok'] and [row['name'] for row in accepted['databases']] == [database]
            actual.append(canonical(accepted))
            work = {'$cond': [{'$eq': ['$name', database]}, 5_000_000, 0]}
            expression = {'$reduce': {'input': {'$range': [0, work]}, 'initialValue': 0,
                                      'in': {'$add': ['$$value', 1]}}}
            command['filter'] = {'$and': [{'name': database}, {'$expr': {'$eq': [expression, -1]}}]}
            command['maxTimeMS'] = 100
            expired = run(address, 'admin', command, captured, 'filter deadline', bounded=True)
            assert expired.get('code') == 50, dict(expired)
            actual.append(canonical(expired))
        finally:
            raw_command(address, database, {'dropDatabase': 1})
            observe(captured, expected is None)
        if expected is not None:
            assert actual == expected
        expected = actual
    return len(actual)
