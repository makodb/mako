"""Update replies and stored BSON compared with the pinned MongoDB server."""
from copy import deepcopy
from bson import BSON, Binary, Decimal128, Int64, ObjectId, Regex
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from pymongo.errors import OperationFailure


def outcome(database, command):
    try:
        reply = database.command(command)
    except OperationFailure as error:
        return ('command_error', error.code)
    return {key: ([{'index': error['index'], 'code': error['code']}
                   for error in value] if key == 'writeErrors' else value)
            for key, value in reply.items() if key in ['ok', 'n', 'nModified', 'writeErrors', 'upserted']}


def normalize_inferred_roots(row, names):
    # MongoDB collects upsert equalities in a hash map. Only permute these
    # explicitly marked seed fields, leaving their slots, values, nested BSON
    # order and the relative order of update-created fields intact.
    names = names.intersection(row)
    if len(names) < 2:
        return row
    ordered = iter(sorted(names))
    keys = [next(ordered) if key in names else key for key in row]
    return {key: row[key] for key in keys}


def update_cases(addresses, client):
    sources = [{'_id': 1}, {'_id': 1, 'a': 1, 'b': None},
               {'_id': 1, 'a': {'b': 2, 'c': 3}, 'keep': 9},
               {'_id': 1, 'a': [1, {'b': 2}, None], 'keep': 9},
               {'_id': 1, 'a': []}, {'_id': {'x': 1}, 'a': [1, 2, 3]}]
    mutations = [{}, {'x': 1}, {'_id': 1, 'a': 1}, {'a': 1, '_id': 1},
                 {'_id': 1.0}, {'_id': 2}, {'_id': []}, {'a': {'$x': 1}},
                 {'a': 1, '$bad': 1}, {'a.b': 1}, {'$set': {}}, {'$unset': {}},
                 {'$setOnInsert': {'_id': 2, 'a.b': 9}}]
    for path in ['a', 'a.b', 'a.b.c', 'a.0', 'a.1', 'a.4', 'a.4.x',
                 'a.0.x', 'a.01', 'a.-1', 'new.2.a', '_id', '_id.x',
                 '$bad', 'a.$bad']:
        mutations.extend([{'$set': {path: 9}}, {'$unset': {path: 1}}])
    for value in [None, 1, Int64(1), 1.0, Decimal128('1.00'), float('nan'),
                  [1, 2], {'b': 2, 'c': 3}, {'c': 3, 'b': 2}, Regex('a', 'i'), Binary(b'abc')]:
        mutations.append({'$set': {'a': value}})
    mutations += [
        {'$set': {'_id': 1}}, {'$set': {'_id.x': 1}}, {'$set': {'_id': 1.0}},
        {'$set': {'a': 1, 'a.b': 2}}, {'$set': {'a.b': 2}, '$unset': {'a': 1}},
        {'$set': {'a': 1}, '$setOnInsert': {'a': 1}}, {'$set': {'a.b': 1, 'a.c': 2}},
        {'$set': {'new.10': 1, 'new.2': 2, 'new.01': 3, 'new.1': 4}},
        {'$set': {'x.a10': 1, 'x.a2': 1, 'x.1a': 1, 'x.2': 1, 'x.10': 1, 'x.0z': 1}},
        {'$set': {'': 1}}, {'$set': {'a..b': 1}}, {'$set': {'a.': 1}},
        {'$set': []}, {'$wat': {}}, {'$set': {'x': 1}, 'a': 1},
        {'$set': {'a.1500001': 1}}, {'$set': {'a.4294967296': 1}},
        {'$set': {'$.a': 1}}, {'$set': {'a.$.$': 1}},
        {'$set': {'before': 1, 'keep.x': 2}},
    ]
    cases = []
    unordered_seed_fields = {}
    for source in sources:
        for update in mutations:
            cases.append(([source], [{'q': {}, 'u': update}], True))
    for query in [{}, {'_id': 1}, {'_id': {'$eq': 1}}, {'_id': {'$in': [1]}},
                  {'_id': {'$gt': 1}}, {'_id.x': 1}, {'a': 1, 'b.c': 2},
                  {'z': 1, 'a': 2}, {'a': {'x': 1}, 'a.y': 2},
                  {'$and': [{'a': 1}, {'a': 1}]}, {'a': {'$all': [1, 2]}},
                  {'$or': [{'_id': 1}]}, {'$or': [{'_id': 1}, {'_id': 2}]}]:
        for update in [{}, {'x': 1}, {'_id': 2, 'x': 1}, {'a': 1, '$bad': 1},
                       {'$set': {'x': 1}}, {'$set': {'a.b': 9}}, {'$set': {'_id': 2}},
                       {'$unset': {'_id': 1}}, {'$setOnInsert': {'new': 1}},
                       {'$set': {'a': 2}, '$setOnInsert': {'new': 1}}, {'$set': {'$bad': 1}}]:
            for upsert in [False, True]:
                if (upsert and next(iter(update), '').startswith('$')
                        and query in [{'a': 1, 'b.c': 2}, {'z': 1, 'a': 2}]):
                    unordered_seed_fields[len(cases)] = {path.split('.')[0] for path in query}
                cases.append(([], [{'q': query, 'u': update, 'upsert': upsert}], True))
    positional_rows = [{'_id': 1, 'a': [1, {'b': 2}, {'b': 3}], 'b': [0, 2]},
                       {'_id': 2, 'a': [3, 2, 1]}, {'_id': 3, 'a': []}]
    for query in [{}, {'a': 2}, {'a.b': 2}, {'b': 2}, {'a': {'$gt': 1}},
                  {'a': {'$elemMatch': {'b': {'$gte': 2}}}},
                  {'$or': [{'a': 2}, {'b': 2}]}]:
        for update in [{'$set': {'a.$': 9}}, {'$set': {'a.$.b': 9}},
                       {'$unset': {'a.$': 1}}, {'$unset': {'a.$.b': 1}},
                       {'$set': {'a.$': 9, 'a.0': 7}}, {'$setOnInsert': {'a.$': 9}}]:
            for multi in [False, True]:
                cases.append((positional_rows, [{'q': query, 'u': update, 'multi': multi}], True))
    for ordered in [False, True]:
        for failing in [{'q': {}, 'u': {'$set': {'a.b': 1}}, 'multi': True},
                        {'q': {}, 'u': {'$set': {'_id': 9}}},
                        {'q': {}, 'u': {'a': 1}, 'multi': True},
                        {'q': {}, 'u': {'$wat': {}}}, {'q': {'a': {'$wat': 1}}, 'u': {}},
                        {'q': {}}, {'u': {}}, {'q': 1, 'u': {}}, {'q': {}, 'u': 1},
                        {'q': {}, 'u': {}, 'multi': 1}, {'q': {}, 'u': {}, 'upsert': 1},
                        {'q': {}, 'u': {}, 'what': 1}]:
            cases.append(([{'_id': 1}, {'_id': 2, 'a': 1}, {'_id': 3}],
                          [{'q': {'_id': 1}, 'u': {'$set': {'first': 1}}}, failing,
                           {'q': {}, 'u': {'$set': {'last': 1}}, 'multi': True}], ordered))
    for row in [{'_id': 1, '$bad': 1}, {'_id': 1, '$ref': 'c', '$id': 1}, {'_id': 1}]:
        for update in [{'$set': {'x': 1}}, {'$set': {'$bad': 2}}, {'$unset': {'$bad': 1}},
                       {'x': 1, '$ref': 'c', '$id': 1}, {'x': 1, '$ref': 1, '$id': 1},
                       {'x': 1, '$ref': 'c'}, {'x': 1, '$id': 1}, {'x': 1, '$db': 1},
                       {'$set': {'$ref': 'c', '$id': 1}}, {'$unset': {'$ref': 1}},
                       {'$unset': {'$id': 1}}]:
            cases.append(([row], [{'q': {}, 'u': update}], True))
    cases.append(([{'_id': 1, 'a': 1}], [{'q': {'_id': 1, 'a': 2}, 'u': {'$set': {'a': 3}}, 'upsert': True}], True))
    for flag in ['multi', 'upsert']:
        cases.append(([{'_id': 1}], [{'q': {}, 'u': {}, flag: None}], True))
    expected = None
    for address in reversed(addresses):
        # Backfill boundary cases contain 1.5 million array elements. Allow
        # the debug server time to encode and return their complete BSON.
        with client(address, socketTimeoutMS=60000) as connection:
            database = connection.update_compatibility
            raw_rows = database.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual = []
            for index, (rows, statements, ordered) in enumerate(cases):
                database.rows.delete_many({})
                if rows:
                    database.rows.insert_many(deepcopy(rows))
                reply = outcome(database, {'update': 'rows', 'updates': statements, 'ordered': ordered})
                stored = list(raw_rows.find({}).sort('_id'))
                if isinstance(reply, dict):
                    for entry in reply.get('upserted', []):
                        if isinstance(entry['_id'], ObjectId):
                            generated = entry['_id']
                            assert any(row['_id'] == generated for row in stored)
                            for row_index, row in enumerate(stored):
                                if row['_id'] == generated:
                                    row = dict(row)
                                    row['_id'] = 'generated_object_id'
                                    stored[row_index] = row
                            entry['_id'] = 'generated_object_id'
                if index in unordered_seed_fields:
                    stored = [normalize_inferred_roots(row, unordered_seed_fields[index]) for row in stored]
                result = (reply, [row.raw if isinstance(row, RawBSONDocument) else BSON.encode(row) for row in stored])
                if expected is not None:
                    assert result == expected[index], (index, rows, statements, ordered, result, expected[index])
                actual.append(result)
            expected = actual
            # Envelope errors abort before the first statement executes.
            for statements, code in [([], 16)]:
                result = outcome(database, {'update': 'rows', 'updates': statements})
                assert result == ('command_error', code), (statements, result, code)
            # Existing identifiers can exceed the inline STO key limit. Their
            # digest bucket stays valid after both modifiers and replacements.
            large_id = {'key': 'k' * (1024 * 1024 + 100), 'number': Int64(1)}
            database.large_ids.insert_one({'_id': large_id, 'v': 0})
            changed = database.large_ids.update_one({'_id': large_id}, {'$set': {'v': 1}})
            assert (changed.matched_count, changed.modified_count) == (1, 1)
            replacement_id = {**large_id, 'number': 1.0}
            changed = database.large_ids.replace_one({'_id': large_id}, {'_id': replacement_id, 'v': 2})
            assert (changed.matched_count, changed.modified_count) == (1, 1)
            assert BSON.encode(database.large_ids.find_one({'_id': large_id})) == BSON.encode({'_id': replacement_id, 'v': 2})
            # The output document may reach 16 MiB, but an oversized mutation
            # must leave the last committed value intact.
            base = {'_id': 1, 'extra': 'e' * 100, 'payload': ''}
            database.boundary.insert_one(base)
            length = 16 * 1024 * 1024 - len(BSON.encode(base))
            for amount, code in [(length, None), (length + 1, 10334)]:
                reply = outcome(database, {'update': 'boundary', 'updates': [
                    {'q': {'_id': 1}, 'u': {'$set': {'payload': 'p' * amount}}}]})
                assert reply.get('writeErrors', [{}])[0].get('code') == code, (amount, reply)
            result = database.boundary.find_one({'_id': 1})
            assert len(BSON.encode(result)) == 16 * 1024 * 1024
            assert len(result['payload']) == length
    return len(cases) + 5
