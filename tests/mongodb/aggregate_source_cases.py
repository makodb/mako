"""Source dependency projections, empty-document buffering and cursor lifetime."""
from hashlib import sha256
from itertools import product

from bson import BSON, Binary, Code, Decimal128, Int64, Regex

from aggregate_cases import compare, reply
from aggregate_transform_cases import run_cases


def cursor_trace(db, pipeline, batch, change):
    result = reply(db, {'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {'batchSize': batch}})
    trace = []
    changed = False
    while result[0] != 'error':
        _, cursor, rows = result
        trace.append((bool(cursor['id']), [sha256(BSON.encode(row)).digest() for row in rows]))
        if not cursor['id']: break
        if not changed:
            if change == 'drop': db.rows.drop()
            elif change == 'insert': db.rows.insert_one({'_id': 99, 'a': 'new', 'bad': []})
            changed = True
        result = reply(db, {'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})
    if result[0] == 'error': trace.append(result)
    return trace


def aggregate_source_cases(addresses, client):
    return (source_values(addresses, client) + source_empty(addresses, client)
            + source_large(addresses, client) + source_zero_skip(addresses, client)
            + source_memory(addresses, client) + source_memory_types(addresses, client))


def source_values(addresses, client):
    values = [None, 1, 'x', [], [1, 2], [{'x': 1}, 2, {'y': 2}],
              [[{'x': 1}], [], {'x': [1, {'y': 2}]}], {'x': {'y': 1}, 'unused': 2},
              {'0': [1, 2], '00': {'x': 2}}, [{'0': 1}, {'0': {'x': 2}}, 3],
              [Int64(1), Decimal128('1.00')]]
    paths = ['a', 'a.x', 'a.x.y', 'a.0', 'a.0.x', 'a.00', '_id', 'missing']
    cases = []
    for value, path in product(values, paths):
        row = {'_id': 1, 'a': value, 'unused': 7}
        expr = '$' + path
        pipelines = [[{'$set': {'r': expr}}, {'$replaceWith': {'result': '$r'}}],
                     [{'$skip': 1}, {'$project': {'r': expr}}],
                     [{'$replaceWith': {'result': expr, 'kind': {'$type': expr}}}],
                     [{'$project': {'unused': 0}}, {'$replaceWith': {'result': expr}}]]
        for pipeline in pipelines:
            cases.append(([{'_id': 0}, row], pipeline, 1))
        for predicate in [None, 1, {'$exists': False}, {'$type': 'array'}, {'$ne': None}]:
            # The limit prevents moving this match into the source predicate.
            cases.append(([row], [{'$limit': 1}, {'$match': {path: predicate}},
                                  {'$project': {'_id': 1}}], 1))
    for expressions in [['$a', '$a.x'], ['$a.x', '$a.x.y'], ['$_id', '$_id.x'],
                        ['$a.x', '$$ROOT'], ['$missing', '$$ROOT']]:
        cases.append(([{'_id': {'x': 1}, 'a': {'x': {'y': 2}, 'z': 3}}],
                      [{'$replaceWith': {'r': expressions}}], 1))
    for path, rows in product(['', '.', 'a.', '.a', 'a..b', 'a.$x', 'a.0..b', '$ref', 'a.$ref'],
                               [[], [{'_id': 1, 'a': 1}]]):
        query = {path: 1}
        cases.append((rows, [{'$limit': 1}, {'$match': query}, {'$project': {'_id': 1}}], 0))
        cases.append((rows, [{'$limit': 1}, {'$match': query}], 0))
    return run_cases(addresses, client, 'aggregate_source_values', cases)


def source_empty(addresses, client):
    transforms = [{'$project': {'_id': 0, 'r': {'$literal': 1}}},
                  {'$project': {'_id': 0, 'r': '$missing'}},
                  {'$replaceWith': {'r': 1}}, {'$replaceWith': {}},
                  {'$project': {'a': 0}}, {'$set': {'a': 1}}, {'$set': {}}]
    pipelines = [[stage] for stage in transforms]
    for stage, prefix in product(transforms, [[{'$match': {'_id': 1}}], [{'$skip': 1}],
                                             [{'$limit': 40}], [{'$limit': 1}]]):
        pipelines.append(prefix + [stage])
    pipelines += [[stage, {'$count': 'n'}] for stage in transforms]
    cases = list(product(pipelines, [0, 1, 2, 10], ['none', 'drop', 'insert']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.aggregate_source_empty
            actual = []
            for pipeline, batch, change in cases:
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'a': i} for i in range(3)])
                actual.append(cursor_trace(db, pipeline, batch, change))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def source_large(addresses, client):
    pipelines = [
        [{'$set': {'r': 1}}], [{'$replaceWith': '$$ROOT'}],
        [{'$replaceWith': {'r': '$_id'}}], [{'$replaceWith': {'r': '$a'}}],
        [{'$project': {'a': 0}}, {'$replaceWith': {'r': '$_id'}}],
        [{'$project': {'_id': 1}}, {'$replaceWith': {'r': '$_id'}}],
        [{'$skip': 1}, {'$project': {'r': '$_id'}}],
        [{'$limit': 40}, {'$replaceWith': {'r': '$_id'}}],
        [{'$set': {'r': {'$size': '$bad'}}}, {'$replaceWith': {'r': '$_id'}}],
        [{'$set': {'r': '$a'}}, {'$replaceWith': {'r': '$_id'}}],
        [{'$unset': 'a'}, {'$count': 'n'}], [{'$count': 'n'}],
        [{'$limit': 40}, {'$project': {'_id': 0, 'r': {'$literal': 1}}}],
        [{'$limit': 40}, {'$replaceWith': {'r': 1}}],
    ]
    cases = list(product(pipelines, ['drop', 'insert']))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection.aggregate_source_large
            actual = []
            for pipeline, change in cases:
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'a': 'x' * (1024*1024), 'bad': []} for i in range(35)])
                actual.append(cursor_trace(db, pipeline, 1, change))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def source_zero_skip(addresses, client):
    pipelines = [[{'$match': {'_id': 1}}],
                 [{'$project': {'a': 1}}, {'$match': {'_id': 1}}],
                 [{'$match': {'_id': 1}}, {'$project': {'a': 1}}],
                 [{'$match': {'_id': 1}}, {'$project': {'r': '$a'}}],
                 [{'$match': {'_id': 1}}, {'$project': {'_id': 0, 'r': {'$literal': 1}}}],
                 [{'$set': {}}, {'$match': {'_id': 1}}]]
    variants = []
    for pipeline in pipelines:
        for position in range(len(pipeline) + 1):
            for count in [1, 3]:
                variants.append(pipeline[:position] + [{'$skip': 0}] * count + pipeline[position:])
    cases = list(product(variants, [0, 1], ['none', 'drop', 'insert']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.aggregate_source_zero_skip
            actual = []
            for pipeline, batch, change in cases:
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'a': i} for i in range(3)])
                actual.append(cursor_trace(db, pipeline, batch, change))
            compare(actual, expected, cases)
            expected = actual
    invalid = [([], [{'$skip': 0}] * 1001, 0),
               ([], [{'$skip': 0}] * 1000 + [{'$limit': 0}], 0),
               ([], [{'$skip': 0}] * 999 + [{'$limit': 0}], 0),
               ([], [{'$skip': 0}, {'$project': {'r': {'$size': 1}}}, {'$skip': 0}], 0)]
    return len(cases) + run_cases(addresses, client, 'aggregate_zero_skip_errors', invalid)


def source_memory(addresses, client):
    # Measured source-buffer cutoffs on the pinned 64-bit MongoDB reference.
    # Each row crosses the 4 MiB buffer limit one byte before the cutoff.
    shapes = [
        ('raw', [{'$set': {'r': 1}}], 143),
        ('whole', [{'$replaceWith': '$$ROOT'}], 143),
        ('dependency', [{'$replaceWith': {'r': '$a'}}], 125),
        ('plain', [{'$project': {'a': 1, '_id': 0}}, {'$set': {'r': 1}}], 125),
        ('computed', [{'$project': {'r': '$a', '_id': 0}}, {'$replaceWith': '$$ROOT'}], 237),
        ('array', [{'$project': {'r': ['$a'], '_id': 0}}, {'$replaceWith': '$$ROOT'}], 293),
        ('two', [{'$project': {'r': '$a', 's': {'$literal': 0}, '_id': 0}}, {'$replaceWith': '$$ROOT'}], 269),
        ('missing', [{'$project': {'r': '$a', 's': '$missing', '_id': 0}}, {'$replaceWith': '$$ROOT'}], 269),
        ('removed', [{'$project': {'r': '$a', 's': '$$REMOVE', '_id': 0}}, {'$replaceWith': '$$ROOT'}], 269),
        ('nested', [{'$project': {'r': {'n': '$a'}, '_id': 0}}, {'$replaceWith': '$$ROOT'}], 482),
        ('nested_two', [{'$project': {'r': {'n': '$a', 'k': {'$literal': 0}}, '_id': 0}}, {'$replaceWith': '$$ROOT'}], 482),
        ('root', [{'$project': {'r': '$$ROOT', '_id': 0}}, {'$replaceWith': '$$ROOT'}], 356),
        ('with_id', [{'$project': {'r': '$a'}}, {'$replaceWith': '$$ROOT'}], 269),
    ]
    cases = [(name, pipeline, cutoff + offset, change)
             for (name, pipeline, cutoff), offset, change in product(shapes, [-1, 0, 1], ['drop', 'insert'])]
    projections = [
        ('root_then_field', {'r': '$$ROOT', 's': '$a', '_id': 0}, 2096946),
        ('field_then_root', {'r': '$a', 's': '$$ROOT', '_id': 0}, 1397913),
        ('root_then_missing', {'r': '$$ROOT', 's': '$missing', '_id': 0}, 4193916),
        ('root_with_id', {'r': '$$ROOT'}, 4193788),
        ('included_a_root', {'a': 1, 'r': '$$ROOT', '_id': 0}, 1397913),
        ('long_name', {'r'*100: '$a', '_id': 0}, 4193907),
        ('nine_fields', dict({'r': '$a', '_id': 0}, **{f's{i}': {'$literal': i} for i in range(8)}), 4193779),
        ('nested_expression', {'r': {'$cond': [True, {'n': '$a'}, None]}, '_id': 0}, 4193822),
    ]
    cases += [(name, [{'$project': projection}, {'$replaceWith': '$$ROOT'}], 4*1024*1024-length+offset, change)
              for (name, projection, length), offset, change in product(projections, [-1, 0, 1], ['drop', 'insert'])]
    # A pushed match must not leave a Document field cache in the source output.
    cases += [(name + '_match', [{'$match': {'$expr': {'$eq': [{'$type': '$a'}, 'string']}}}] + pipeline,
               shrink, change) for name, pipeline, shrink, change in list(cases) if name in ['root', 'root_then_field']]
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection.aggregate_source_memory
            actual = []
            for _, pipeline, shrink, change in cases:
                db.rows.drop()
                db.rows.insert_many([{'_id': 0, 'a': 'x' * (4*1024*1024-shrink), 'pad': 1},
                                     {'_id': 1, 'a': '', 'pad': 1}])
                actual.append(cursor_trace(db, pipeline, 1, change))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def source_memory_types(addresses, client):
    computed = {'r': '$a', 's': '$b', '_id': 0}
    shapes = [
        ('short_binary', Binary(b'x'*13), computed, 306),
        ('long_binary', Binary(b'x'*14), computed, 307),
        ('decimal', Decimal128('1.5'), computed, 301),
        ('long_regex', Regex('x'*20, 'im'), computed, 316),
        ('code_scope', Code('x', {'n': 1}), computed, 346),
        ('empty_object', {}, computed, 386),
        ('empty_array', [], computed, 309),
        ('nested_existing', {'n': 0, 'junk': 1}, {'b.n': '$a', '_id': 0}, 450),
        ('nested_empty', {}, {'b.n': '$a', '_id': 0}, 450),
        ('nested_scalar', 1, {'b.n': '$a', '_id': 0}, 482),
        ('nested_included', {'x': 0, 'junk': 1}, {'b.n': '$a', 'b.x': 1, '_id': 0}, 482),
    ]
    cases = [(name, operand, projection, cutoff+offset, change)
             for (name, operand, projection, cutoff), offset, change in product(shapes, [-1, 0, 1], ['drop', 'insert'])]
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection.aggregate_source_memory_types
            actual = []
            for _, operand, projection, shrink, change in cases:
                db.rows.drop()
                db.rows.insert_many([{'_id': 0, 'a': 'x' * (4*1024*1024-shrink), 'b': operand},
                                     {'_id': 1, 'a': '', 'b': operand}])
                pipeline = [{'$project': projection}, {'$replaceWith': '$$ROOT'}]
                actual.append(cursor_trace(db, pipeline, 1, change))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)
