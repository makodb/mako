"""Streaming array expansion, path writes, stage composition and cursor state."""
from itertools import product

from bson import BSON, Binary, Decimal128, Int64, Regex
from pymongo.errors import OperationFailure

from aggregate_cases import compare
from aggregate_source_cases import cursor_trace
from aggregate_transform_cases import run_cases


def aggregate_unwind_cases(addresses, client):
    return (unwind_values(addresses, client) + unwind_parser(addresses, client)
            + unwind_composition(addresses, client) + unwind_movement(addresses, client)
            + unwind_cursors(addresses, client) + unwind_large(addresses, client)
            + unwind_path_contexts(addresses, client) + field_path_commands(addresses, client))


def unwind_values(addresses, client):
    rows = [{'_id': 1}, {'_id': 1, 'a': None}, {'_id': 1, 'a': []},
            {'_id': 1, 'a': 7}, {'_id': 1, 'a': [1, None, [], {'x': 1}]},
            {'_id': 1, 'a': {'b': [1, 2], '0': [3, 4]}},
            {'_id': 1, 'a': [{'b': [1, 2]}, {'b': [3]}]},
            {'_id': 1, 'z': 1, 'a': [], 'tail': 2},
            {'_id': 1, 'a': {'x': 1, 'b': [], 'tail': 2}, 'tail': 3}]
    specs = ['$a', '$a.b', '$a.0']
    specs += [{'path': path, 'preserveNullAndEmptyArrays': preserve, 'includeArrayIndex': index}
              for path, preserve, index in product(['$a', '$a.b'], [False, True],
                                                  ['i', 'a', 'a.b', 'a.b.i', 'z.i', '_id'])]
    cases = [([row], [{'$unwind': spec}], batch)
             for row, spec, batch in product(rows, specs, [0, 1, 10])]
    for scalar in [False, '', Binary(b'x'), Decimal128('1.00'), Regex('x'), Int64(2**63-1)]:
        cases.append(([{'_id': 1, 'a': scalar}], [{'$unwind': {'path': '$a', 'includeArrayIndex': 'i'}}], 1))
    return run_cases(addresses, client, 'aggregate_unwind_values', cases, more=1)


def unwind_parser(addresses, client):
    specs = [None, True, 1, [], {}, '', 'a', '$', '$a.', '$a..b', '$a.$x', '$a\0b',
             {'path': 1}, {'path': '$a', 'preserveNullAndEmptyArrays': 1},
             {'path': '$a', 'includeArrayIndex': 1}, {'path': '$a', 'includeArrayIndex': ''},
             {'path': '$a', 'includeArrayIndex': '$i'}, {'path': '$a', 'includeArrayIndex': 'a..i'},
             {'path': '$a', 'includeArrayIndex': 'a.$i'}, {'path': '$a', 'includeArrayIndex': 'a\0i'},
             {'path': '$a', 'extra': 1}, {'preserveNullAndEmptyArrays': True},
             {'includeArrayIndex': 'i'}, {'path': '$a', 'strict': False}]
    for path in ['$ref', '$id', '$db', 'a.$ref', 'a.$id', 'a.$db', 'a.$recordId', '名字']:
        specs.append({'path': '$' + path, 'includeArrayIndex': 'i'})
    for count in [128, 129, 199, 200, 201]:
        specs += ['$' + '.'.join(['a'] * count), {'path': '$a', 'includeArrayIndex': '.'.join(['i'] * count)}]
    for first, second in product(['path', 'preserveNullAndEmptyArrays', 'includeArrayIndex', 'unknown'], repeat=2):
        if first != second:
            specs.append({first: 1, second: 1})
    cases = [(rows, [{'$unwind': spec}], batch)
             for rows, spec, batch in product([[], [{'_id': 1, 'a': [1]}]], specs, [0, 10])]
    cases += [([], [{'$unwind': '$a'}] * count, 0) for count in [1000, 1001]]
    cases += [([], [{'$unwind': None}, {'$unknown': 1}], 0),
              ([], [{'$project': {'r': {'$size': 1}}}, {'$unwind': None}], 0)]
    cases += [([{'_id': 1, 'a': [1, 2]}], [{'$unwind': '$a'}] * 1000, 0),
              ([{'_id': 1, 'a': [1, 2]}], [{'$unwind': {'path': '$a', 'preserveNullAndEmptyArrays': True}}] * 999 + [{'$limit': 1}], 0)]
    for count in [498, 499, 500, 501]:
        cases.append(([], [{'$unwind': {'path': '$a', 'preserveNullAndEmptyArrays': True}}] * count + [{'$limit': 1}], 0))
        cases.append(([], [{'$count': 'n'}] * count, 0))
    cases += [([], [{'$unwind': {'path': '$a', 'preserveNullAndEmptyArrays': True}}] * 998
               + [{'$limit': 1}, {'$project': {'r': {'$size': 1}}}], 0),
              ([], [{'$count': 'n'}] * 501 + [{'$project': {'r': {'$size': 1}}}], 0),
              ([], [{'$count': 'n'}] * 501 + [{'$count': 1}], 0)]
    return run_cases(addresses, client, 'aggregate_unwind_parser', cases, more=1)


def unwind_composition(addresses, client):
    sources = [[{'_id': i, 'a': [1, 2, 3], 'b': [10, 20]} for i in range(3)],
               [{'_id': 1, 'a': [], 'b': [10, 20]}, {'_id': 2, 'a': [4, 5], 'b': [30]}],
               [{'_id': 1, 'a': [[1, 2], [3], []], 'b': [10, 20]}],
               [{'_id': 1, 'a': [{'b': [1, 2]}, {'b': [3]}], 'b': [10, 20]}]]
    heads = [[{'$unwind': '$a'}], [{'$unwind': '$a'}, {'$unwind': '$b'}],
             [{'$unwind': '$a'}, {'$unwind': '$a'}], [{'$unwind': '$a'}, {'$unwind': '$a.b'}],
             [{'$count': 'n'}, {'$set': {'a': [0, 1, 2], 'b': [3, 4]}}, {'$unwind': '$a'}],
             [{'$unwind': '$a'}, {'$count': 'n'}, {'$set': {'a': ['$n', '$n']}}, {'$unwind': '$a'}]]
    tails = [[], [{'$limit': 1}], [{'$limit': 2}], [{'$skip': 1}],
             [{'$skip': 2}, {'$limit': 1}], [{'$limit': 1}, {'$unwind': '$b'}],
             [{'$count': 'n'}], [{'$unwind': '$b'}, {'$limit': 2}, {'$count': 'n'}]]
    cases = [(rows, head + tail, batch) for rows, head, tail, batch in product(sources, heads, tails, [0, 1, 3])]
    for preserve, tail, batch in product([False, True], tails, [0, 1, 3]):
        head = [{'$unwind': {'path': '$a', 'preserveNullAndEmptyArrays': preserve}},
                {'$limit': 2}, {'$limit': 1}, {'$unwind': {'path': '$b', 'preserveNullAndEmptyArrays': preserve}}]
        cases.append((sources[0], head + tail, batch))
    return run_cases(addresses, client, 'aggregate_unwind_composition', cases, more=1)


def unwind_movement(addresses, client):
    specs = ['$a', {'path': '$a', 'includeArrayIndex': 'i'},
             {'path': '$a.b', 'includeArrayIndex': 'a.i', 'preserveNullAndEmptyArrays': True}]
    queries = [{'_id': 99}, {'_id': 1}, {'a': 1}, {'a.b': 99}, {'a.0': 1}, {'i': 0}, {'a.i': 0},
               {'a': 1, '_id': 99}, {'$or': [{'_id': 99}, {'a': 1}]},
               {'$expr': False}, {'$expr': {'$eq': ['$a', 1]}},
               {'$expr': {'$eq': ['$$ROOT', None]}}, {'$expr': {'$eq': [{'$size': '$a'}, 2]}}]
    rows = [{'_id': 1, 'a': [1, 2], 'bad': 1}, {'_id': 2, 'a': {'b': [1, 2]}, 'bad': 1}]
    cases = []
    for spec, query, batch in product(specs, queries, [0, 1, 10]):
        cases.append((rows, [{'$unwind': spec}, {'$match': query}], batch))
        cases.append((rows, [{'$set': {'r': {'$size': '$bad'}}}, {'$unwind': spec}, {'$match': query}], batch))
    for tail in [[{'$project': {'_id': 1}}], [{'$replaceWith': {'r': '$a'}}], [{'$count': 'n'}]]:
        for spec in specs:
            cases.append((rows, [{'$unwind': spec}] + tail, 1))
    return run_cases(addresses, client, 'aggregate_unwind_movement', cases, more=1)


def unwind_cursors(addresses, client):
    pipelines = [[{'$unwind': '$a'}], [{'$unwind': '$a'}, {'$unwind': '$b'}],
                 [{'$match': {'_id': 1}}, {'$unwind': '$a'}],
                 [{'$unwind': '$a'}, {'$match': {'_id': 1}}],
                 [{'$unwind': '$a'}, {'$limit': 2}],
                 [{'$unwind': {'path': '$a', 'preserveNullAndEmptyArrays': True}}, {'$limit': 2}],
                 [{'$limit': 2}, {'$unwind': '$a'}],
                 [{'$unwind': '$a'}, {'$limit': 1}, {'$unwind': '$b'}],
                 [{'$count': 'n'}, {'$set': {'a': [1, 2, 3]}}, {'$unwind': '$a'}]]
    cases = list(product(pipelines, [3, 35], [0, 1, 3], ['drop', 'insert']))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection.aggregate_unwind_cursors
            actual = []
            for pipeline, count, batch, change in cases:
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'a': [1, 2, 3], 'b': [4, 5]} for i in range(count)])
                actual.append(cursor_trace(db, pipeline, batch, change))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def unwind_large(addresses, client):
    heads = [[{'$project': {'_id': 0, 'a': ['$payload', '$payload', '$payload']}}],
             [{'$project': {'_id': 0, 'a': ['$payload', '$payload'], 'b': [1, 2, 3]}}]]
    tails = [[{'$unwind': '$a'}], [{'$unwind': '$a'}, {'$limit': 1}],
             [{'$unwind': '$a'}, {'$count': 'n'}],
             [{'$unwind': '$a'}, {'$unwind': '$b'}, {'$limit': 2}, {'$project': {'b': 1}}]]
    cases = [(head + tail, batch, change) for head, tail, batch, change in product(heads, tails, [1, 2], ['drop', 'insert'])]
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection.aggregate_unwind_large
            actual = []
            for pipeline, batch, change in cases:
                db.rows.drop()
                db.rows.insert_one({'_id': 1, 'payload': 'x' * (9*1024*1024)})
                actual.append(cursor_trace(db, pipeline, batch, change))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def unwind_path_contexts(addresses, client):
    cases = []
    for paths in [['a.', 'b\0c'], ['b\0c', 'a.'], ['a.$', 'b\0c']]:
        cases.append(([], [{'$unset': paths}], 0))
    paths = ['a\0b', 'a.$searchSortValues'] + ['.'.join(['a']*count) for count in [128, 129, 199, 200, 201]]
    for path in paths:
        pipelines = [[{'$project': {'r': '$'+path}}], [{'$set': {'r': '$'+path}}],
                     [{'$replaceWith': '$'+path}], [{'$match': {'$expr': '$'+path}}], [{'$unset': path}],
                     [{'$project': {'r': '$$ROOT.'+path}}], [{'$project': {'r': '$$NOW.'+path}}]]
        if '\0' not in path:
            pipelines += [[{'$project': {path: 1}}], [{'$set': {path: {'$literal': 1}}}],
                          [{'$project': {path: 1}}, {'$unwind': '$a'}]]
        cases += [(rows, pipeline, batch) for rows, pipeline, batch in product([[], [{'_id': 1, 'a': [1]}]], pipelines, [0, 10])]
    return run_cases(addresses, client, 'aggregate_unwind_paths', cases, more=1)


def field_path_commands(addresses, client):
    paths = ['a\0b', 'a.$searchSortValues'] + ['.'.join(['a']*count) for count in [128, 129, 199, 200, 201]]
    queries = []
    for path in paths:
        queries += [({'$expr': '$'+path}, None), ({}, {'r': '$'+path})]
        if '\0' not in path:
            queries.append(({}, {path: 1}))
    cases = list(product([[], [{'_id': 1, 'a': [1]}]], queries))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.unwind_field_path_commands
            actual = []
            for rows, (query, projection) in cases:
                db.rows.delete_many({})
                if rows: db.rows.insert_many(rows)
                try:
                    actual.append(('ok', [BSON.encode(row) for row in db.rows.find(query, projection, batch_size=1)]))
                except OperationFailure as error:
                    actual.append(('error', error.code, error.details.get('codeName')))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)
