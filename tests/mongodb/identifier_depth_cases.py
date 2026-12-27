"""Identifier validation and canonical keys at the BSON nesting boundaries."""
from hashlib import sha256

from bson import BSON, Int64
from pymongo.errors import OperationFailure

from cursor_resource_cases import wire_database
from insert_growth_cases import sequence_database
from update_cases import outcome
from wire_depth_cases import nested


def digest(rows):
    return [sha256(BSON.encode(row)).hexdigest() for row in rows]


def read(wire, query, hint=None):
    try:
        command = {'find': 'rows', 'filter': query, 'singleBatch': True}
        if hint is not None:
            command['hint'] = hint
        result = wire.command(command)
        assert result['cursor']['id'] == 0
        return ('rows', digest(result['cursor']['firstBatch']))
    except OperationFailure as error:
        return ('error', error.code)


def identifier_depth_cases(addresses, client):
    expected = None
    for address in reversed(addresses):
        actual = []
        with client(address) as connection:
            database = connection.identifier_depth
            for transport, factory in [('body', wire_database), ('sequence', sequence_database)]:
                with factory(address, 'identifier_depth') as wire:
                    for kind in ['object', 'array', 'scope']:
                        depths = [127, 128, 129, 177, 178, 179, 180, 198, 199, 200] if kind != 'scope' else [63, 64, 65, 89, 98, 99, 100, 101]
                        for depth in depths:
                            for leaf in [1, {}]:
                                database.rows.drop()
                                identifier = nested(kind, depth, leaf)
                                equivalent = nested(kind, depth, Int64(1) if leaf == 1 else {})
                                if kind == 'array':
                                    identifier = {'a': identifier}
                                    equivalent = {'a': equivalent}
                                row = {'_id': identifier, 'marker': 1, 'value': 0}
                                result = [outcome(wire, {'insert': 'rows', 'documents': [row]})]
                                result += [read(wire, query) for query in [{}, {'_id': identifier}, {'_id': {'$eq': equivalent}}]]
                                stored = list(database.rows.find({}))
                                result.append(read(wire, {}, '_id_'))
                                if isinstance(result[0], dict) and result[0]['n']:
                                    assert BSON.encode(stored[0]) == BSON.encode(row)
                                    # MongoDB 8.0.38 terminates while decoding the
                                    # duplicate-key error for 100 nested scopes. Keep
                                    # that defect outside the shared healthy-server
                                    # comparison; Mako must return a duplicate error.
                                    if kind != 'scope' or depth < 100:
                                        result.append(outcome(wire, {'insert': 'rows', 'documents': [
                                            {'_id': equivalent, 'marker': 2}]}))
                                    elif address == addresses[0]:
                                        duplicate = wire.command({'insert': 'rows', 'documents': [
                                            {'_id': equivalent, 'marker': 2}]})
                                        errors = duplicate['writeErrors']
                                        assert [(error['index'], error['code']) for error in errors] == [(0, 11000)], duplicate
                                        assert errors[0]['keyPattern'] == {'_id': 1}
                                        assert BSON.encode(errors[0]['keyValue']) == BSON.encode({'_id': equivalent})
                                    result.append(outcome(wire, {'update': 'rows', 'updates': [
                                        {'q': {'_id': identifier}, 'u': {'$set': {'value': 1}}}]}))
                                    # A scope at the wire limit can be read by a shallower
                                    # predicate even when its literal identifier no longer
                                    # fits inside a query envelope.
                                    result.append(outcome(wire, {'update': 'rows', 'updates': [
                                        {'q': {'marker': 1}, 'u': {'$set': {'value': 2}}}]}))
                                    result.append(read(wire, {}))
                                    result.append(outcome(wire, {'delete': 'rows', 'deletes': [
                                        {'q': {'marker': 1}, 'limit': 1}]}))
                                    assert list(database.rows.find({})) == []
                                assert wire.command({'ping': 1})['ok'] == 1
                                if expected is not None:
                                    assert result == expected[len(actual)], (transport, kind, depth, leaf, result, expected[len(actual)])
                                actual.append(result)
            expected = actual
    return len(expected)
