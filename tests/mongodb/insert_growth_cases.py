"""Original insert size, generated identifiers and updates on enlarged records."""
from contextlib import contextmanager
from copy import deepcopy
from hashlib import sha256
import socket
import struct

from bson import BSON, Int64, ObjectId, Timestamp
from pymongo.errors import OperationFailure

from update_cases import outcome


MAXIMUM = 16 * 1024 * 1024


@contextmanager
def sequence_database(address, name):
    host, port = address.rsplit(':', 1)
    with socket.create_connection((host, int(port)), timeout=120) as connection, connection.makefile('rb') as reader:
        class Database:
            def command(self, command):
                command = dict(command)
                documents = command.pop('documents', None)
                payload = b'\0' * 5 + BSON.encode({**command, '$db': name})
                if documents is not None:
                    sequence = b'documents\0' + b''.join(BSON.encode(row) for row in documents)
                    payload += b'\1' + struct.pack('<i', len(sequence) + 4) + sequence
                connection.sendall(struct.pack('<iiii', len(payload) + 16, 19, 0, 2013) + payload)
                header = reader.read(16)
                assert len(header) == 16, 'server closed a valid insert sequence'
                size, _, response_to, opcode = struct.unpack('<iiii', header)
                assert response_to == 19 and opcode == 2013 and 21 <= size <= 48_000_000
                body = reader.read(size - 16)
                assert len(body) == size - 16 and body[:5] == b'\0' * 5
                reply = BSON(body[5:]).decode()
                if not reply['ok']:
                    raise OperationFailure(reply['errmsg'], reply['code'], reply)
                return reply
        yield Database()


def sized(document, length):
    document = deepcopy(document)
    document['pad'] = ''
    document['pad'] = 'x' * (length - len(BSON.encode(document)))
    assert len(BSON.encode(document)) == length
    return document


def fingerprint(row):
    row = dict(row)
    if isinstance(row.get('_id'), ObjectId):
        row['_id'] = ObjectId('000000000000000000000001')
    encoded = BSON.encode(row)
    return len(encoded), sha256(encoded).hexdigest()


def insert_growth_cases(addresses, client):
    expected = None
    for address in reversed(addresses):
        actual = []
        with client(address, socketTimeoutMS=120000) as connection, sequence_database(address, 'insert_growth') as wire:
            database = connection.insert_growth
            database.clock.drop()
            database.clock.insert_one({'_id': 1})
            for transport in [database, wire]:
                for delta in [-17, -16, -1, 0, 1]:
                    for identifier in ['missing', 'valid', 'invalid']:
                        database.rows.drop()
                        row = {'a': Timestamp(0, 0)}
                        if identifier != 'missing':
                            row['_id'] = 1 if identifier == 'valid' else []
                        row = sized(row, MAXIMUM + delta)
                        database.clock.update_one({}, {'$currentDate': {'t': {'$type': 'timestamp'}}})
                        before = database.clock.find_one({})['t']
                        reply = outcome(transport, {'insert': 'rows', 'documents': [row]})
                        after = database.command({'find': 'clock', 'projection': {
                            't': '$$CLUSTER_TIME'}, 'limit': 1})['cursor']['firstBatch'][0]['t']
                        error = 10334 if delta > 0 else (53 if identifier == 'invalid' else None)
                        assert reply.get('writeErrors', [{}])[0].get('code') == error, (delta, identifier, reply)
                        stored = list(database.rows.find({}))
                        if error is not None:
                            assert stored == [] and after == before
                        else:
                            assert len(stored) == 1 and before < stored[0]['a'] == after
                            assert next(iter(stored[0])) == '_id'
                            assert len(BSON.encode(stored[0])) == MAXIMUM + delta + (17 if identifier == 'missing' else 0)
                            stored[0]['a'] = Timestamp(1, 1)
                        actual.append((reply, [fingerprint(row) for row in stored]))
            for ordered in [False, True]:
                database.rows.drop()
                large = sized({'a': 1}, MAXIMUM)
                reply = outcome(wire, {'insert': 'rows', 'ordered': ordered, 'documents': [
                    large, {'_id': [], 'a': 2}, large]})
                assert reply['n'] == (1 if ordered else 2)
                assert reply['writeErrors'] == [{'index': 1, 'code': 53}]
                rows = list(database.rows.find({}).batch_size(1))
                assert len(rows) == reply['n']
                assert all(len(BSON.encode(row)) == MAXIMUM + 17 for row in rows)
                actual.append((reply, [fingerprint(row) for row in rows]))
            if expected is not None:
                assert actual == expected, [(i, a, b) for i, (a, b) in enumerate(zip(actual, expected)) if a != b]
            expected = actual
    return len(expected)


def insert_growth_updates(addresses, client):
    mutations = [
        ('set-noop', {'$set': {'a': 1}}), ('set-same-size', {'$set': {'a': 2}}),
        ('inc-same-size', {'$inc': {'a': 1}}), ('set-growing', {'$set': {'a': Int64(2)}}),
        ('unset-missing', {'$unset': {'absent': 1}}), ('empty', {'$set': {}}),
        ('object', {'$set': {'c': {'w': 2}}}), ('array', {'$set': {'b': [3, 4]}}),
        ('array-element', {'$set': {'b.0': 3}}), ('nested', {'$set': {'c.v': 2}}),
        ('string', {'$set': {'s': 'def'}}), ('type-same-width', {'$set': {'i': 1.0}}),
        ('array-sort-noop', {'$push': {'b': {'$each': [], '$sort': 1}}}),
        ('array-sort', {'$push': {'b': {'$each': [], '$sort': -1}}}),
        ('array-pop', {'$pop': {'b': 1}}), ('rename', {'$rename': {'s': 't'}}),
        ('unset-array', {'$unset': {'b.0': 1}}), ('pull-noop', {'$pull': {'b': 99}}),
        ('all-elements', {'$inc': {'b.$[]': 1}}),
        ('unset-pad', {'$unset': {'pad': 1}}),
        ('pipeline-empty', []), ('pipeline-noop', [{'$set': {'a': 1}}]),
        ('pipeline-change', [{'$set': {'a': 2}}]), ('pipeline-shrink', [{'$unset': 'pad'}]),
        ('replacement', None), ('replacement-without-id', None), ('replacement-changed', None),
    ]
    expected = None
    for address in reversed(addresses):
        actual = []
        with client(address, socketTimeoutMS=120000) as connection:
            database = connection.insert_growth_updates
            for length in [256, MAXIMUM]:
                source = sized({'a': 1, 'b': [1, 2], 'c': {'v': 1}, 's': 'abc', 'i': Int64(1)}, length)
                for query_kind in ['literal', 'explicit', 'scan', 'matched-upsert']:
                    for label, update in mutations:
                        database.rows.drop()
                        assert database.command({'insert': 'rows', 'documents': [source]})['n'] == 1
                        original = database.rows.find_one({})
                        if label == 'replacement':
                            update = original
                        elif label == 'replacement-without-id':
                            update = source
                        elif label == 'replacement-changed':
                            update = {**original, 'a': 2}
                        query = {'_id': original['_id']}
                        if query_kind == 'explicit':
                            query = {'_id': {'$eq': original['_id']}}
                        elif query_kind == 'scan':
                            query = {}
                        reply = outcome(database, {'update': 'rows', 'updates': [
                            {'q': query, 'u': update, 'upsert': query_kind == 'matched-upsert'}]})
                        result = (reply, fingerprint(database.rows.find_one({})))
                        index = len(actual)
                        if expected is not None:
                            assert result == expected[index], (length, query_kind, label, result, expected[index])
                        actual.append(result)
            for kind in ['replacement', 'modifier', 'pipeline']:
                database.rows.drop()
                value = sized({'a': 1}, MAXIMUM)
                update = value if kind == 'replacement' else ({'$set': value} if kind == 'modifier' else [{'$set': value}])
                reply = outcome(database, {'update': 'rows', 'updates': [
                    {'q': {'_id': 1}, 'u': update, 'upsert': True}]})
                assert reply['writeErrors'] == [{'index': 0, 'code': 17420}], (kind, reply)
                assert database.rows.find_one({}) is None
                actual.append(reply)
            expected = actual
    return len(expected)
