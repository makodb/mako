"""Cursor admission must not impose a shared limit on valid execution plans."""
from hashlib import sha256
from itertools import product
from contextlib import contextmanager
import socket
import struct

from bson import BSON, Regex
from bson.raw_bson import RawBSONDocument
from pymongo.errors import OperationFailure
from aggregate_cases import compare, reply


@contextmanager
def wire_database(address, name):
    """Use separate connections without PyMongo's implicit session ownership."""
    host, port = address.rsplit(':', 1)
    with socket.create_connection((host, int(port)), timeout=120) as connection, connection.makefile('rb') as reader:
        class Database:
            def command(self, command):
                if isinstance(command, RawBSONDocument):
                    elements = command.raw[4:-1] + BSON.encode({'$db': name})[4:-1]
                    encoded = struct.pack('<i', len(elements)+5) + elements + b'\0'
                else:
                    encoded = BSON.encode({**command, '$db': name})
                body = b'\0'*5 + encoded
                connection.sendall(struct.pack('<iiii', len(body)+16, 1, 0, 2013) + body)
                header = reader.read(16)
                assert len(header) == 16, 'server closed the connection'
                size, _, response_to, opcode = struct.unpack('<iiii', header)
                assert response_to == 1 and opcode == 2013 and 21 <= size <= 48_000_000
                body = reader.read(size-16)
                assert len(body) == size-16 and body[:5] == b'\0'*5
                response = BSON(body[5:]).decode()
                if not response['ok']:
                    raise OperationFailure(response['errmsg'], response['code'], response)
                return response
        yield Database()


def opening(kind, batch, disk=False):
    if kind == 'find':
        return {'find': 'rows', 'sort': {'rank': 1}, 'batchSize': batch, 'allowDiskUse': disk}
    pipeline = [{'$sort': {'rank': 1}}]
    if kind == 'residual':
        pipeline.insert(0, {'$set': {'rank': '$_id'}})
    return {'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {'batchSize': batch}, 'allowDiskUse': disk}


def normalized(result):
    if result[0] == 'error':
        return result
    _, cursor, rows = result
    return bool(cursor['id']), [sha256(BSON.encode(row)).hexdigest() for row in rows]


def more(db, cursor):
    return reply(db, {'getMore': cursor, 'collection': 'rows', 'batchSize': 1})


def kill(db, cursors):
    result = db.command({'killCursors': 'rows', 'cursors': cursors})
    assert set(result['cursorsKilled']) == set(cursors), result
    assert not any(result[key] for key in ['cursorsNotFound', 'cursorsAlive', 'cursorsUnknown']), result


def drain(db, command):
    result = reply(db, command)
    trace = []
    last = None
    while result[0] != 'error':
        trace.append(normalized(result))
        cursor = result[1]['id']
        if not cursor:
            break
        last = cursor
        result = more(db, cursor)
    if result[0] == 'error':
        trace.append(result)
    if last is not None:
        # Both exhaustion and execution failure dispose of the old cursor.
        trace.append(normalized(more(db, last)))
    return trace


def sorted_cursors(addresses, client):
    kinds = ['find', 'source', 'residual']
    cases = list(product([6, 10, 12], kinds, [0, 1], [False, True]))
    concurrent = list(product(kinds, [0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=120000) as connection, wire_database(address, 'cursor_resources') as db, wire_database(address, 'cursor_resources') as peer:
            setup = connection.cursor_resources
            actual = []
            current = None
            for count, kind, batch, disk in cases:
                if current != count:
                    setup.rows.drop()
                    setup.rows.insert_many([{'_id': i, 'rank': count-i, 'payload': 'x'*(9*1024*1024)} for i in range(count)])
                    current = count
                actual.append(drain(db, opening(kind, batch, disk)))
            # Each sort fits its own budget. Their combined retained state is
            # larger than both the removed registry cap and one sort's budget.
            setup.rows.delete_many({'_id': {'$gte': 6}})
            for kind, batch in concurrent:
                trace, cursors = [], []
                for _ in range(3):
                    result = reply(db, opening(kind, batch))
                    trace.append(normalized(result))
                    assert result[0] != 'error', (kind, batch, result)
                    cursors.append(result[1]['id'])
                assert len(set(cursors)) == len(cursors) and all(cursors)
                # A pooled connection may continue or cancel any unowned cursor.
                for cursor in cursors:
                    trace.append(normalized(more(peer, cursor)))
                trace.append(drain(peer, {'find': 'rows', 'filter': {'_id': 0}, 'projection': {'_id': 1}}))
                kill(peer, [cursors[1]])
                trace.append(normalized(more(db, cursors[1])))
                for cursor in [cursors[0], cursors[2]]:
                    trace.append(normalized(more(db, cursor)))
                kill(db, [cursors[0], cursors[2]])
                # Fresh work remains usable after the large plans are released.
                trace.append(drain(db, opening(kind, batch)))
                actual.append(trace)
            compare(actual, expected, cases + [('concurrent', *case) for case in concurrent])
            expected = actual
    return len(cases) + len(concurrent)


def many_cursors(addresses, client):
    condition = {'$in': [Regex(f'a{index}') for index in range(400)]}
    cases = [({'find': 'rows', 'batchSize': 0}, 1030),
             ({'aggregate': 'rows', 'pipeline': [], 'cursor': {'batchSize': 0}}, 1030),
             ({'find': 'rows', 'batchSize': 0, 'filter': {'a': condition}}, 20),
             ({'find': 'rows', 'batchSize': 0, 'projection': {'a': {'$elemMatch': condition}}}, 20)]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection, wire_database(address, 'cursor_admission') as db, wire_database(address, 'cursor_admission') as peer:
            setup = connection.cursor_admission
            setup.rows.drop()
            setup.rows.insert_many([{'_id': i, 'a': ['a1']} for i in range(3)])
            actual = []
            for command, count in cases:
                cursors, trace = [], []
                try:
                    for _ in range(count):
                        result = reply(db, command)
                        assert result[0] != 'error', (len(cursors), result)
                        trace.append(normalized(result))
                        cursors.append(result[1]['id'])
                    assert len(set(cursors)) == count and all(cursors)
                    for cursor in [cursors[0], cursors[-1]]:
                        trace.append(normalized(more(peer, cursor)))
                finally:
                    if cursors:
                        kill(peer, cursors)
                for cursor in [cursors[0], cursors[-1]]:
                    trace.append(normalized(more(db, cursor)))
                trace.append(drain(db, command))
                actual.append(trace)
            compare(actual, expected, [(list(command), count) for command, count in cases])
            expected = actual
    return len(cases)


def sorted_batches(addresses, client):
    cases = [{'find': 'rows', 'sort': sort, 'batchSize': batch, 'limit': limit, 'filter': query}
             for sort, batch, limit, query in product([{}, {'rank': 1}, {'_id': 1}, {'_id': -1}],
                 [0, 1, 3, 4], [0, 2, 3, 4], [{}, {'_id': 1}, {'_id': {'$eq': 1}}])]
    cases += [{'find': 'rows', 'sort': sort, 'batchSize': batch, 'limit': limit,
               'skip': skip, 'hint': {'$natural': 1}}
              for sort, batch, limit, skip in product([{'rank': 1}, {'_id': 1}], [0, 1, 3, 4], [1, 2, 3], [0, 1])]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.sort_cursor_batches
            db.rows.drop()
            db.rows.insert_many([{'_id': i, 'rank': 3-i} for i in range(3)])
            actual = [drain(db, command) for command in cases]
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def cursor_resource_cases(addresses, client):
    return sorted_batches(addresses, client) + sorted_cursors(addresses, client) + many_cursors(addresses, client)
