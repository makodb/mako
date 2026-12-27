"""Array mutations compared with MongoDB, including stored BSON and write counts."""
from collections import Counter
from itertools import permutations, product

from bson import BSON, Binary, Decimal128, Int64, MaxKey, MinKey, Regex, Timestamp
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from pymongo.errors import OperationFailure
from update_cases import outcome


def array_update_cases(addresses, client):
    cases = []
    def add(row, operator, operand, path='a', query=None, **options):
        cases.append(([] if row is None else [row],
                      [{'q': {} if query is None else query,
                        'u': {operator: {path: operand}}, **options}], True))

    missing = object()
    numbers = [1, Int64(1), 1.0, Decimal128('1.00'), 0, -0.0,
               float('nan'), Decimal128('NaN'), float('inf'), Decimal128('Infinity')]
    literals = numbers + [None, True, 'x', 'X', Regex('x', 'i'), Regex('x'),
                          Binary(b'abc'), Timestamp(3, 4), MinKey(), MaxKey(),
                          {}, {'x': 1}, {'x': 1, 'y': 2}, {'y': 2, 'x': 1}, [], [1, 2]]
    rows = [{'_id': 1, **({} if value is missing else {'a': value})}
            for value in [missing, None, 2, {}, [], [1, 2, 1], literals]]
    operands = {
        '$push': literals + [{'$each': []}, {'$each': [1, 2]}, {'$each': 1},
                             {'$slice': 1}, {'$each': [], '$slice': 0},
                             {'$each': [], '$sort': 1}, {'$each': [3], 'x': 1},
                             {'x': 1, '$each': [3]}],
        '$addToSet': literals + [{'$each': []}, {'$each': [1, Int64(1), 2, 1.0]},
                                 {'$each': 1}, {'$each': [3], 'x': 1},
                                 {'x': 1, '$each': [3]}, {'$each': literals + literals}],
        '$pop': numbers + [-1, 0, 2, -2, None, True, {}, [], '1'],
        '$pullAll': [[literal] for literal in literals] + [[], literals, 1, {}, None],
        '$pull': literals + [{'$gt': 1}, {'$in': [1, 2]}, {'$eq': [1, 2]},
                             {'$regex': 'x'}, {'$elemMatch': {'x': 1}}, {'$bad': 1}],
    }
    for operator, values in operands.items():
        for row, operand in product(rows, values):
            if operator == '$push' and row is rows[-1] and operand == {'$each': [], '$sort': 1}:
                # Large arrays with equal numeric keys are checked separately.
                continue
            add(row, operator, operand)
        for operand in values:
            add(None, operator, operand)
        for invalid in [[], None, 1, 'a']:
            cases.append(([], [{'q': {}, 'u': {operator: invalid}}], True))
        cases.append(([{'_id': 1}], [{'q': {}, 'u': {operator: {}}}], True))

    push_rows = [[], [1], [1, 2], [2, 1], [1, 1.0, Int64(1)],
                 [None, {}, {'x': None}], [{'x.y': 2, 'x': {'y': 1}}, {'x.y': 1, 'x': {'y': 2}}],
                 [{'x': [{'y': 2}]}, {'x': {'y': 1}}], [{'x': [2]}, {'x': [1]}],
                 [{'x': {'0': 2}}, {'x': [1]}, {'x': {'00': 3}}],
                 [{'x': [1, 2]}, {'x': 1}], [{'x': 2, 'y': 1}, {'x': 2, 'y': 2}]]
    for values, each, sort in product(push_rows, [[], [1]],
                                     [1, -1, {'x': 1}, {'x.y': 1}, {'x.0': 1},
                                      {'x.00': 1}, {'x': 1, 'y': -1}]):
        add({'_id': 1, 'a': values}, '$push', {'$each': each, '$sort': sort, '$slice': len(values)})
    for position, slice_value, sort in product([None, -10, -2, -1, 0, 1, 10],
                                              [None, -10, -2, -1, 0, 1, 2, 10], [None, 1, -1]):
        operand = {'$each': [4, 0]}
        operand.update({key: value for key, value in [('$position', position), ('$slice', slice_value),
                                                     ('$sort', sort)] if value is not None})
        add({'_id': 1, 'a': [1, 3, 2]}, '$push', operand)
    for order in permutations([('$each', [4, 0]), ('$position', -1), ('$sort', 1), ('$slice', -3)]):
        add({'_id': 1, 'a': [1, 3, 2]}, '$push', dict(order))
    for value in [1.5, -1.5, float('nan'), float('inf'), Decimal128('1.5'), 2.0**63,
                  Decimal128('9223372036854775807'), Int64(-9223372036854775808),
                  Int64(9223372036854775807), Decimal128('1.00000000000000000000001'),
                  Decimal128('-0.9999999999999999999999999'), 1.0, Decimal128('1'),
                  True, '1', [], {}, None, 0]:
        add({'_id': 1, 'a': [1, 2]}, '$pop', value)
        for modifier in ['$position', '$slice', '$sort']:
            add({'_id': 1, 'a': [1, 2]}, '$push', {'$each': [], modifier: value})
    for sort in [{}, {'': 1}, {'a..b': 1}, {'$x': 1}, {'a.$': 1}, {'a.0': 1},
                 {'x': True}, {'x': Decimal128('1.00000000000000000000001')}]:
        add({'_id': 1, 'a': [2, 1]}, '$push', {'$each': [], '$sort': sort})

    operations = [('$pop', 1), ('$pop', -1), ('$pull', 1), ('$pullAll', []), ('$pullAll', [1]),
                  ('$addToSet', {'$each': []}), ('$addToSet', 1), ('$push', {'$each': []}),
                  ('$push', {'$each': [], '$sort': 1}), ('$push', {'$each': [1], '$slice': 0})]
    paths = ['missing.x', 'a', 'a.x', 'a.0', 'a.1', 'a.2.b', 'a.9', 'a.9.b', 'a.-1', 'a.01',
             'a.4294967295', 'a.4294967296', '_id', '_id.x', '', 'a..b', '$.a', 'a.$.$']
    for row, path, (operator, operand) in product(
            rows[:5] + [{'_id': {'x': [1, 2]}, 'a': [1, [], {'b': [1]}]}], paths, operations):
        # Appending at the largest valid index fails the existing padding limit;
        # removals must leave an out-of-range array unchanged.
        add(row, operator, operand, path)
    for field, values, (operator, operand) in product(
            ['$bad', '$id', '$ref', '$db'], [[], [1]], operations):
        add({'_id': 1, field: values}, operator, operand, field)
    for row, (operator, operand) in product(
            [{'_id': 1, '$ref': 'c', '$id': [1]}, {'_id': 1, '$ref': 'c', '$id': 1, '$db': 'd'},
             {'_id': {'x': []}}, {'_id': {'x': [1]}}], operations):
        for path in ['$id', '_id.x']:
            add(row, operator, operand, path)

    pull_values = [0, 1, 2, None, True, 'x', 'X', 'xx', Regex('x', 'i'), Regex('x'),
                   [1, 2], [0, 3], [], [[1]], {}, {'x': 1}, {'x': [1, 2]}, {'x': None},
                   {'x': 1, 'y': 2}, {'y': 2, 'x': 1}, {'x': {'$where': 'true'}},
                   {'$ref': 'c', '$id': 1}, {'$ref': 'c', '$id': 1, 'more': 2},
                   {'$id': 1, '$ref': 'c'}, {'$id': 1}, {'$ref': {'x': 1}}]
    conditions = [
        {}, {'$comment': 'hi'}, {'$and': [{'x': 1}]}, {'$or': [{'x': 1}, {'y': 2}]},
        {'$nor': [{'x': 1}]}, {'$not': {'$eq': 1}}, {'$gt': 0, '$not': {'$eq': 1}},
        {'$not': {'$eq': 1}, '$gt': 0}, {'$options': 'i', '$regex': 'x'},
        {'$ref': 'c', '$id': 1}, {'$id': 1, '$ref': 'c'}, {'$id': 1}, {'$ref': 'c'},
        {'$ref': {'$eq': 'c'}}, {'$id': {'$gt': 0}}, {'$ref': {'x': 1}}, {'$ref.x': 1},
        {'$db': 'd'}, {'$eq': 1, 'x': 1}, {'x': 1, '$eq': 1},
        {'$where': 'true'}, {'$text': {'$search': 'x'}}, {'$expr': True},
        {'x': 1, '$where': 'true'}, {'$eq': {'$expr': True}}, {'x': {'$expr': True}},
        {'x': {'$eq': {'$where': 'true'}}}, {'$elemMatch': {'$where': 'true'}},
        {'$elemMatch': {'$expr': True}}, {'$elemMatch': {'x': 1}},
        {'$elemMatch': {'$gt': 0, '$lt': 3}}, {'$all': [1, 2]}, {'$all': []},
        {'$all': [{'$elemMatch': {'$gt': 0}}]}, {'$size': 2}, {'$exists': True},
        {'$exists': False}, {'$type': 'array'}, {'$type': 'number'}, {'$type': ['null', 'object']},
        {'$mod': [2, 0]}, {'$bitsAllSet': 1}, {'$bitsAnyClear': [0, 2]},
        {'$in': [1, Regex('x', 'i')]}, {'$nin': [None, 1]}, {'$in': [[1, 2]]},
        {'$gte': 1, '$lt': 2}, {'x': {'$ne': 1}}, {'x': {'$exists': False}},
        {'$and': [{'$expr': True}]}, {'$or': [{'x': {'$eq': {'$expr': True}}}]},
    ]
    for condition in conditions + [{op: value} for op in ['$eq', '$ne', '$gt', '$lte']
                                    for value in [None, 1, [1, 2], {'x': 1}, Regex('x')]]:
        for row in [{'_id': 1, 'a': pull_values}, {'_id': 1}, None]:
            add(row, '$pull', condition)

    for operator, operand in operations:
        for query in [{'_id': 1}, {'_id': {'x': [1]}}, {'_id': 1, 'a': [1, 2]},
                      {'_id': 1, 'a': {'$eq': []}}]:
            add(None, operator, operand, query=query, upsert=True)
        for query in [{}, {'a.x': 1}, {'a': {'$elemMatch': {'x': 1}}}]:
            add({'_id': 1, 'a': [{'x': 1, 'b': [1, 2]}, {'x': 2, 'b': []}]},
                operator, operand, 'a.$.b', query=query)
        for ordered in [True, False]:
            cases.append(([{'_id': 1, 'a': [1, 2]}, {'_id': 2, 'a': 1}, {'_id': 3}],
                          [{'q': {}, 'u': {operator: {'a': operand}}, 'multi': True},
                           {'q': {}, 'u': {'$set': {'after': 1}}, 'multi': True}], ordered))
        for update in [{operator: {'a': operand, 'a.x': operand}},
                       {operator: {'a': operand}, '$set': {'a': 1}},
                       {operator: {'a': operand}, '$set': {'z.x': 1}},
                       {operator: {'a': operand, 'b': operand}}]:
            cases.append(([{'_id': 1, 'a': [1, 2], 'b': [], 'z': 1}],
                          [{'q': {}, 'u': update}], True))

    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.array_update_compatibility
            raw = database.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual, differences = [], []
            for index, (rows, statements, ordered) in enumerate(cases):
                database.rows.delete_many({})
                if rows:
                    database.rows.insert_many(rows)
                reply = outcome(database, {'update': 'rows', 'updates': statements, 'ordered': ordered})
                result = (reply, [row.raw for row in raw.find({}).sort('_id')])
                if expected is not None and result != expected[index]:
                    differences.append((index, rows, statements, result, expected[index]))
                actual.append(result)
            assert not differences, (len(differences), differences[:15])
            expected = actual
    return (len(cases) + sort_tie_cases(addresses, client) + dbref_query_cases(addresses, client)
            + large_array_cases(addresses, client))


def sort_tie_cases(addresses, client):
    # MongoDB explicitly leaves the order of ties unspecified. A slice may
    # retain any tied members, but must preserve their BSON and sort-key ranks.
    count = 0
    for address in addresses:
        with client(address) as connection:
            rows = connection.array_sort_ties.rows
            for size, direction, slice_value in product([17, 32, 100], [1, -1], [None, 0, 10, -10]):
                source = [{'k': index % 3, 'i': Int64(index)} for index in range(size)]
                rows.delete_many({})
                rows.insert_one({'_id': 1, 'a': source})
                operand = {'$each': [], '$sort': {'k': direction}}
                if slice_value is not None:
                    operand['$slice'] = slice_value
                reply = rows.update_one({}, {'$push': {'a': operand}})
                assert reply.matched_count == reply.modified_count == 1
                stored = rows.find_one({})['a']
                keys = sorted([value['k'] for value in source], reverse=direction == -1)
                if slice_value is not None:
                    keys = keys[slice_value:] if slice_value < 0 else keys[:slice_value]
                assert [value['k'] for value in stored] == keys
                assert Counter(BSON.encode(value) for value in stored) <= Counter(BSON.encode(value) for value in source)
                count += 1
            groups = [[MinKey()], [None], [float('nan'), Decimal128('NaN')], [0, -0.0],
                      [1, Int64(1), 1.0, Decimal128('1.00')], [float('inf'), Decimal128('Infinity')],
                      ['X'], ['x'], [{}], [[1]], [Binary(b'abc')], [True], [Timestamp(3, 4)], [Regex('x')], [MaxKey()]]
            ranks = {BSON.encode({'v': value}): rank for rank, group in enumerate(groups) for value in group}
            source = [value for group in reversed(groups) for value in group] * 2
            for direction in [1, -1]:
                rows.delete_many({})
                rows.insert_one({'_id': 1, 'a': source})
                reply = rows.update_one({}, {'$push': {'a': {'$each': [], '$sort': direction}}})
                assert reply.modified_count == 1
                stored = [BSON.encode({'v': value}) for value in rows.find_one({})['a']]
                assert Counter(stored) == Counter(BSON.encode({'v': value}) for value in source)
                assert [ranks[value] for value in stored] == sorted([ranks[value] for value in stored], reverse=direction == -1)
                count += 1
    return count // len(addresses)


def dbref_query_cases(addresses, client):
    queries = [{'$ref': 'c'}, {'$id': 1}, {'$db': 'd'}, {'$ref': {'$eq': 'c'}},
               {'$id': {'$gt': 0}}, {'$ref': {'x': 1}}, {'$ref.x': 1}]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.dbref_query
            database.rows.insert_many([{'_id': 1, '$ref': 'c', '$id': 1},
                                       {'_id': 2, '$id': 1, '$ref': 'c'},
                                       {'_id': 3, '$ref': {'x': 1}, '$id': 2}])
            actual = []
            for query in queries:
                try:
                    actual.append([row['_id'] for row in database.rows.find(query, {'_id': 1}).sort('_id')])
                except OperationFailure as error:
                    actual.append(('command_error', error.code))
            if expected is not None:
                assert actual == expected, (actual, expected)
            expected = actual
    return len(queries)


def large_array_cases(addresses, client):
    # Maximum-size BSON transformations can exceed five seconds in debug builds.
    length = 16 * 1024 * 1024 - len(BSON.encode({'_id': 1, 'a': ['']}))
    payload = 'p' * length
    for address in addresses:
        with client(address, socketTimeoutMS=30_000) as connection:
            database = connection.large_array_updates
            rows = database.rows
            rows.insert_one({'_id': 1, 'a': []})
            original = BSON.encode({'_id': 1, 'a': [payload]})
            assert len(original) == 16 * 1024 * 1024
            for update, modified, error in [
                ({'$push': {'a': payload}}, 1, None),
                ({'$addToSet': {'a': payload}}, 0, None),
                ({'$push': {'a': 1}}, 0, 10334),
                ({'$addToSet': {'a': 1}}, 0, 10334),
                ({'$push': {'a': {'$each': [1], '$slice': 1}}}, 1, None),
                ({'$push': {'a': {'$each': [], '$sort': 1}}}, 1, None),
            ]:
                reply = outcome(database, {'update': 'rows', 'updates': [{'q': {'_id': 1}, 'u': update}]})
                assert reply.get('writeErrors', [{}])[0].get('code') == error, reply
                assert reply['nModified'] == modified, reply
                assert BSON.encode(rows.find_one({'_id': 1})) == original
            assert rows.update_one({'_id': 1}, {'$pull': {'a': payload}}).modified_count == 1
            assert rows.find_one({'_id': 1}) == {'_id': 1, 'a': []}
            rows.insert_one({'_id': 2, 'a': [Int64(index) for index in range(10_000)]})
            assert rows.update_one({'_id': 2}, {'$addToSet': {'a': {
                '$each': list(range(5_000, 15_000)) * 2}}}).modified_count == 1
            expected = [Int64(index) for index in range(10_000)] + list(range(10_000, 15_000))
            assert BSON.encode(rows.find_one({'_id': 2})) == BSON.encode({'_id': 2, 'a': expected})
            rows.update_one({'_id': 2}, {'$pull': {'a': {'$mod': [2, 1]}}})
            expected = [value for value in expected if value % 2 == 0]
            rows.update_one({'_id': 2}, {'$pullAll': {'a': list(range(4_000, 8_000))}})
            expected = [value for value in expected if not 4_000 <= value < 8_000]
            assert BSON.encode(rows.find_one({'_id': 2})) == BSON.encode({'_id': 2, 'a': expected})
            rows.update_one({'_id': 2}, {'$push': {'a': {'$each': [], '$sort': -1, '$slice': 100}}})
            assert BSON.encode(rows.find_one({'_id': 2})) == BSON.encode({'_id': 2, 'a': expected[::-1][:100]})
    return 11
