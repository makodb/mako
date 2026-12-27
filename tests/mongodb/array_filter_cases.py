"""Dynamic update paths, filter selection, merge conflicts and stored BSON."""
from itertools import product
from collections.abc import Mapping

from bson import BSON, Decimal128, Int64, Regex, Timestamp
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from update_cases import outcome


def array_filter_cases(addresses, client):
    cases = []
    omitted = object()
    def add(row, update, filters=omitted, query=None, **options):
        statement = {'q': {} if query is None else query, 'u': update, **options}
        if filters is not omitted:
            statement['arrayFilters'] = filters
        cases.append(([] if row is None else [row], [statement], True))

    rows = [None, {'_id': 1}, {'_id': 1, 'a': None}, {'_id': 1, 'a': 2},
            {'_id': 1, 'a': {}}, {'_id': 1, 'a': []}, {'_id': 1, 'a': [0, 1, 2]},
            {'_id': 1, 'a': [[1], [2], []]}, {'_id': 1, 'a': {'b': [1]}},
            {'_id': 1, 'a': [{'x': 1, 'b': [1, 2]}, {'x': 2, 'b': []}, {}]},
            {'_id': {'x': [1, 2]}, 'a': [{'x': [1]}, {}]}]
    operations = [('$set', 3), ('$inc', 1), ('$mul', 2), ('$min', 1), ('$max', 5),
                  ('$unset', 1), ('$setOnInsert', 3), ('$bit', {'or': Int64(1)}),
                  ('$push', 1), ('$push', {'$each': [2, 1], '$sort': 1, '$slice': 3}),
                  ('$addToSet', {'$each': [1, 1.0, 2]}), ('$pop', -1), ('$pull', 1), ('$pullAll', [1])]
    paths = ['a.$[]', 'a.$[].x', 'a.$[].$[]', 'a.$[].b.$[]', 'a.$[i]',
             'a.$[i].x', 'a.$[i].b.$[j]', 'a.b.$[]', 'a.0.x.$[]', 'a.$[].missing.$[]',
             'a.$[].x.$[]', 'a.$[].$[i]', '_id.x.$[]']
    for row, path, (operator, value) in product(rows, paths, operations):
        filters = ([{'i': {'$gte': 1}}] if '$[i]' in path else []) + ([{'j': 1}] if '$[j]' in path else [])
        add(row, {operator: {path: value}}, filters)

    invalid_filters = [omitted, None, [], {}, 1, [1], [None], [None, {'i': 1}], [{'i': 1}, None],
                       [None, 1], [None, {}], [[]], [{}], [{'$comment': 'x'}],
                       [{'i': 1}], [{'j': 1}], [{'i': 1}, {'i': 2}], [{'i': 1, 'j': 1}],
                       [{'I': 1}], [{'i_': 1}], [{'1': 1}], [{'$expr': True}],
                       [{'$where': 'true'}], [{'$text': {'$search': 'x'}}],
                       [{'i': {'$wat': 1}}], [{'i': {'$eq': {'$where': 'x'}}}]]
    for filters, query, update in product(invalid_filters, [{}, {'a': {'$wat': 1}}],
            [{'$set': {'a.$[i]': 3}}, {'$set': {'a.$[]': 3}}, {'$set': {'b': 1}}, {'b': 1},
             {'$wat': {}}, {'$set': {'a': 1, 'a.x': 1}}]):
        add({'_id': 1, 'a': [0, 1, 2]}, update, filters, query)
    for path, filters in product(['a.$[i', 'a.$[]x', '$[].a', '$[i].a', 'a.$[I]',
                                  'a.$[i_]', 'a.$[i1]', 'a.$[iA]', 'a.$[é]', 'a..$[]',
                                  'a.$[].', 'a.$[].$.$', 'a.$[i]]'],
                                 [[], [{'i': 1}], [{'i1': 1}], [{'iA': 1}]]):
        for row in [None, {'_id': 1, 'a': [1]}, {'_id': 1, 'a': {}}]:
            add(row, {'$set': {path: 3}}, filters)

    values = [None, True, 0, 1, Int64(1), Decimal128('1.0'), 2, 'x', 'X', Regex('x', 'i'),
              [], [1], [1, 2], [[1]], {}, {'x': 1}, {'x': 2}, {'x': [1, 2]},
              {'x': {'y': 1}}, [{'x': 1}], {'x': 1, 'y': 2}, {'$ref': 'c', '$id': 1}]
    predicates = [1, None, [1], {}, {'x': 1}, Regex('x', 'i'), {'$gte': 1}, {'$ne': 1},
                  {'$not': {'$gt': 1}}, {'$in': [1, Regex('x')]}, {'$nin': [None, 1]},
                  {'$type': 'array'}, {'$exists': False}, {'$size': 1}, {'$mod': [2, 0]},
                  {'$bitsAllSet': 1}, {'$elemMatch': {'x': 1}}, {'$elemMatch': {'$gt': 0}},
                  {'$all': [1, 2]}, {'$eq': {'$expr': True}}, {'$gt': 0, '$lt': 2}]
    for path, predicate in product(['i', 'i.x', 'i.0', 'i.x.y', 'i.$ref'], predicates):
        add({'_id': 1, 'a': values}, {'$set': {'a.$[i]': 'matched'}}, [{path: predicate}])
    for filters in [[{'$and': [{'i.x': 1}, {'i.y': 2}]}], [{'$nor': [{'i.x': 1}]}],
                    [{'$or': [{'i': 1}, {'i': 2}]}], [{'$and': [{'i': 1}, {'j': 1}]}],
                    [{'$and': [{'$comment': 'x'}, {'i': 1}]}], [{'i': {'$exists': True}, '$comment': 'x'}]]:
        add({'_id': 1, 'a': values}, {'$set': {'a.$[i]': 'matched'}}, filters)

    conflicts = [
        {'$set': {'a.$[].x': 3, 'a.$[i].y': 4}},
        {'$set': {'a.$[].x': 3, 'a.$[i].x': 4}},
        {'$set': {'a.$[i].x': 3, 'a.$[j].x': 4}},
        {'$set': {'a.$[i].x': 3, 'a.$[j].y': 4}},
        {'$set': {'a.0.x': 3, 'a.$[i].y': 4}},
        {'$set': {'a.$[i].x': 3, 'a.0.y': 4}},
        {'$set': {'a.$[].x': 3, 'a.$[i].x.y': 4}},
        {'$setOnInsert': {'a.$[].x': 3}, '$set': {'a.$[i].x': 4}},
        {'$set': {'a.$[i].b.$[].x': 3, 'a.$[j].b.$[].x': 4}},
        {'$set': {'a.$[i].b.$[].x': 3, 'a.$[j].b.$[k].x': 4}},
        {'$set': {'a.$[i].b.$[].x': 3, 'a.$[j].b.x': 4}},
        {'$set': {'a.$[i].b.$': 3, 'a.$[j].b.0': 4}},
        {'$set': {'a.$[].x': 3}, '$rename': {'source': 'target'}},
        {'$set': {'a.$[].x': 3}, '$rename': {'a.0.x': 'target'}},
        {'$set': {'a.$[].x': 3}, '$rename': {'source': 'a.0.y'}},
    ]
    conflict_rows = [None, {'_id': 1, 'a': []}, {'_id': 1, 'a': [{'x': 1}, {'x': 2}]},
                     {'_id': 1, 'a': [{'x': 1, 'b': []}, {'x': 2, 'b': [{'x': 1}]}]},
                     {'_id': 1, 'a': [{'x': 1, 'b': [1, 2]}], 'source': 3},
                     {'_id': 1, 'a': [{'x': 1, 'b': 1}]}]
    for row, update, second in product(conflict_rows, conflicts, [1, 2, 3]):
        filters = []
        if '$[i]' in str(update): filters.append({'i.x': 1})
        if '$[j]' in str(update): filters.append({'j.x': second})
        if '$[k]' in str(update): filters.append({'k.x': 1})
        add(row, update, filters)
    for path in ['a.$[].b.$', 'a.$.b.$[]', 'a.$[i].b.$', 'a.$[].$']:
        for row, query in product(conflict_rows, [{}, {'a.x': 1}, {'a.b': 1}, {'a': {'$elemMatch': {'x': 1}}}]):
            filters = [{'i.x': 1}] if '$[i]' in path else []
            add(row, {'$set': {path: 3}}, filters, query)
    for (operator, operand), query in product(operations,
            [{'_id': 1}, {'_id': 1, 'a': []}, {'_id': 1, 'a': [1, 2]},
             {'_id': 1, 'a': 1}, {'_id': 1, 'a': {'$eq': [[1], [2]]}}]):
        add(None, {operator: {'a.$[]': operand}}, [], query, upsert=True)
        add(None, {operator: {'a.$[i]': operand}}, [{'i': 1}], query, upsert=True)
    for field, values, (operator, operand) in product(
            ['$bad', '$ref', '$id', '$db'], [[], [1], [[1], []]], operations):
        add({'_id': 1, field: values}, {operator: {field + '.$[]': operand}}, [])
    for root, value, suffix, (operator, operand) in product(
            ['$bad', '$ref', '$id', '$db'], [omitted, {}, {'x': 1}, [1], [[1]], {'x': [1]}],
            ['', '.x', '.0', '.x.0', '.0.0'], [('$set', 2), ('$push', 1), ('$pull', 1), ('$unset', 1), ('$inc', 1)]):
        row = {'_id': 1, **({} if value is omitted else {root: value})}
        add(row, {operator: {root + suffix: operand}})
    for (operator, operand), ordered in product(operations, [True, False]):
        cases.append(([{'_id': 1, 'a': [[1], []]}, {'_id': 2}, {'_id': 3, 'a': [[1]]}],
                      [{'q': {}, 'u': {operator: {'a.$[]': operand}}, 'multi': True},
                       {'q': {}, 'u': {'$set': {'after': 1}}, 'multi': True}], ordered))
    # Envelope errors in a later statement prevent earlier writes. Semantic
    # filter errors occur per statement and obey the ordered batch flag.
    for filters, ordered in product(invalid_filters, [True, False]):
        failing = {'q': {}, 'u': {'$set': {'a.$[i]': 3}}}
        if filters is not omitted: failing['arrayFilters'] = filters
        cases.append(([{'_id': 1, 'a': [1]}],
                      [{'q': {}, 'u': {'$set': {'before': 1}}}, failing,
                       {'q': {}, 'u': {'$set': {'after': 1}}}], ordered))

    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.array_filter_compatibility
            raw = database.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual, differences = [], []
            for index, (source, statements, ordered) in enumerate(cases):
                database.rows.delete_many({})
                if source:
                    database.rows.insert_many(source)
                reply = outcome(database, {'update': 'rows', 'updates': statements, 'ordered': ordered})
                result = reply, [row.raw for row in raw.find({}).sort('_id')]
                if expected is not None and result != expected[index]:
                    differences.append((index, source, statements, result, expected[index]))
                actual.append(result)
            assert not differences, (len(differences), differences[:15])
            expected = actual
    return len(cases) + filter_clock_cases(addresses, client) + large_filter_cases(addresses, client)


def filter_clock_cases(addresses, client):
    stamp = {'$type': 'timestamp'}
    row = {'_id': 1, 'a': [{'x': 1}, {'x': 2}, {'x': 1}], 'z': 1}
    cases = [
        (row, {'$currentDate': {'a.$[].t': stamp}}, []),
        (row, {'$currentDate': {'a.$[i].t': stamp}}, [{'i.x': 1}]),
        (row, {'$currentDate': {'a.$[].b.$[].t': stamp}}, []),
        (row, {'$currentDate': {'a.$[].t': stamp}, '$set': {'z.x': 1}}, []),
        (row, {'$currentDate': {'a.$[].t': stamp, 'a.$[i].t': stamp}}, [{'i.x': 2}]),
        (row, {'$currentDate': {'a.$[].t': stamp}, '$set': {'a.$[i].x.y': 1}}, [{'i.x': 2}]),
        (row, {'$currentDate': {'a.$[].t': stamp}, '$set': {'a.$[i].t.x': 1}}, [{'i.x': 2}]),
        (row, {'$currentDate': {'a.$[].t': stamp}, '$setOnInsert': {'a.$[i].t': 1}}, [{'i.x': 2}]),
        ({'_id': 1, 'a': ['x', 'µ']}, {'$currentDate': {'a.$[i]': stamp}}, [{'i': Regex(r'\C')}]),
        ({'_id': 1, 'a': []}, {'$currentDate': {'a.$[].$': stamp}}, []),
        ({'_id': 1, 'a': [[1], [2]]}, {'$currentDate': {'a.$[].$': stamp}}, []),
        ({'_id': 1, 'a': [[1, 2], [3, 4]]}, {'$currentDate': {'a.$[].$[]': stamp}}, []),
        ({'_id': 1, 'a': [], 'z': 1}, {'$currentDate': {'z': stamp, 'a.$[]': stamp}}, []),
        ({'_id': {'a': [1, 2]}}, {'$currentDate': {'_id.a.$[]': stamp}}, []),
    ]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.array_filter_clock
            database.clock.insert_one({'_id': 1})
            raw = database.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            def tick():
                database.clock.update_one({}, {'$currentDate': {'t': stamp}})
                return database.clock.find_one({})['t']
            actual = []
            for original, update, filters in cases:
                for attempt in range(4):
                    database.rows.delete_many({})
                    database.rows.insert_one(original)
                    before = tick()
                    reply = outcome(database, {'update': 'rows', 'updates': [
                        {'q': {}, 'u': update, 'arrayFilters': filters}]})
                    after = tick()
                    if before.time == after.time:
                        break
                else:
                    raise AssertionError('could not sample array timestamp consumption within one second')
                stored = list(raw.find({}))
                stamps = set()
                def collect(value):
                    if isinstance(value, Timestamp):
                        assert before < value < after
                        stamps.add(value)
                    elif isinstance(value, Mapping):
                        for child in value.values(): collect(child)
                    elif isinstance(value, list):
                        for child in value: collect(child)
                for value in stored: collect(value)
                ranks = {value: Timestamp(1, index + 1) for index, value in enumerate(sorted(stamps))}
                def normalize(value):
                    if isinstance(value, Timestamp): return ranks[value]
                    if isinstance(value, Mapping): return {name: normalize(child) for name, child in value.items()}
                    if isinstance(value, list): return [normalize(child) for child in value]
                    return value
                actual.append((reply, after.inc - before.inc - 1, [BSON.encode(normalize(row)) for row in stored]))
            if expected is not None:
                differences = [(cases[index], value, expected[index]) for index, value in enumerate(actual)
                               if value != expected[index]]
                assert not differences, differences
            expected = actual
    return len(cases)


def large_filter_cases(addresses, client):
    # Maximum-size BSON transformations can exceed five seconds in debug builds.
    for address in addresses:
        with client(address, socketTimeoutMS=30_000) as connection:
            rows = connection.large_array_filters.rows
            original = {'_id': 1, 'a': [{'x': Int64(index), 'y': [0, 1, 2]} for index in range(10_000)]}
            rows.insert_one(original)
            reply = rows.update_one({}, {'$inc': {'a.$[i].x': 1, 'a.$[i].y.$[j]': 2},
                                         '$set': {'a.$[k].flag': True}}, array_filters=[
                                             {'i.x': {'$mod': [2, 0]}}, {'j': {'$gte': 1}}, {'k.x': {'$mod': [2, 1]}}])
            assert reply.matched_count == reply.modified_count == 1
            expected = {'_id': 1, 'a': [{'x': Int64(index + 1), 'y': [0, 3, 4]} if index % 2 == 0
                                       else {'x': Int64(index), 'y': [0, 1, 2], 'flag': True}
                                       for index in range(10_000)]}
            assert BSON.encode(rows.find_one({})) == BSON.encode(expected)
            reply = rows.update_one({}, {'$set': {'a.$[i].x': 1}}, array_filters=[{'i.x': {'$lt': 0}}])
            assert reply.matched_count == 1 and reply.modified_count == 0
            assert BSON.encode(rows.find_one({})) == BSON.encode(expected)
            boundary = {'_id': 2, 'a': [1, 2], 'payload': ''}
            boundary['payload'] = 'p' * (16 * 1024 * 1024 - len(BSON.encode(boundary)))
            rows.insert_one(boundary)
            reply = outcome(rows.database, {'update': 'rows', 'updates': [
                {'q': {'_id': 2}, 'u': {'$set': {'a.$[]': Int64(1)}}}]})
            assert reply.get('writeErrors', [{}])[0].get('code') == 10334, reply
            assert BSON.encode(rows.find_one({'_id': 2})) == BSON.encode(boundary)
            reply = rows.update_one({'_id': 2}, {'$inc': {'a.$[]': 1}})
            assert reply.modified_count == 1
            boundary['a'] = [2, 3]
            assert BSON.encode(rows.find_one({'_id': 2})) == BSON.encode(boundary)
    return 4
