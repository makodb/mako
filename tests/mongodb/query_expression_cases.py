"""$expr filters in reads, writes, catalog queries and restricted contexts."""
from itertools import product
from bson import BSON, Decimal128, Int64
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from pymongo.errors import OperationFailure
from update_cases import outcome


def query_expression_cases(addresses, client):
    bad = {'$slice': [1, 1]}
    dynamic = {'$slice': ['$a', 1]}
    expressions = [None, False, True, 0, 1, '', [], {}, '$a', '$missing', '$$REMOVE',
                   Int64(0), Decimal128('NaN'), Decimal128('1E-6176'),
                   {'$eq': ['$a', 1]}, {'$eq': ['$missing', None]},
                   {'$cmp': ['$a', 1]}, {'$gt': ['$a.x', [1]]},
                   {'$cond': ['$a', True, bad]}, {'$cond': [True, True, bad]},
                   {'$and': [False, bad]}, {'$and': [False, dynamic]},
                   {'$switch': {'branches': [{'case': False, 'then': bad}]}},
                   {'$unknown': 1}, dynamic, {'$not': ['$a']},
                   {'$ifNull': ['$a', '$missing']}, {'$or': [True, dynamic]}]
    queries = []
    for expression in expressions:
        clause = {'$expr': expression}
        queries.extend([
            clause, {'$and': [{'_id': 99}, clause]}, {'$and': [clause, {'_id': 99}]},
            {'$or': [{}, clause]}, {'$or': [clause, {}]}, {'$nor': [clause]},
            {'a': {'$elemMatch': clause}}, {'a': {'$elemMatch': {'x': 1, **clause}}},
            {'a': {'$all': [{'$elemMatch': clause}]}}, {'a': clause},
            {'$and': [clause, {'$unknown': 1}]}, {'$and': [{'$unknown': 1}, clause]},
        ])
    rows = [None, {'_id': 1}, {'_id': 1, 'a': 1}, {'_id': 1, 'a': False},
            {'_id': 1, 'a': [{'x': 1}, {'x': 2}]}]
    cases = list(product(rows, queries))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.query_expression_compatibility
            raw = db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual = []
            for row, query in cases:
                db.rows.delete_many({})
                if row is not None:
                    db.rows.insert_one(row)
                try:
                    found = [value.raw for value in raw.find(query).batch_size(1)]
                except OperationFailure as error:
                    found = ('command_error', error.code)
                updated = outcome(db, {'update': 'rows', 'updates': [{'q': query, 'u': {'$set': {'r': 1}}}]})
                after_update = [value.raw for value in raw.find({})]
                deleted = outcome(db, {'delete': 'rows', 'deletes': [{'q': query, 'limit': 0}]})
                actual.append((found, updated, after_update, deleted, [value.raw for value in raw.find({})]))
            if expected is not None:
                differences = [(i, cases[i], a, b) for i, (a, b) in enumerate(zip(actual, expected)) if a != b]
                assert not differences, (len(differences), differences[:12])
            expected = actual
    return (3 * len(cases) + expression_context_cases(addresses, client, expressions)
            + upsert_creation_cases(addresses, client)
            + expression_execution_cases(addresses, client)
            + expression_clock_cases(addresses, client)
            + delete_staging_cases(addresses, client))


def expression_context_cases(addresses, client, expressions):
    cases = []
    for expression in expressions:
        query = {'$expr': expression}
        cases.extend([
            {'listCollections': 1, 'filter': query, 'nameOnly': True},
            {'update': 'rows', 'updates': [{'q': {}, 'u': [{'$match': query}]}]},
            {'update': 'rows', 'updates': [{'q': query, 'u': {'$set': {'r': 1}}, 'upsert': True}]},
            {'update': 'rows', 'updates': [{'q': {'$or': [{}, query]}, 'u': [], 'upsert': True}]},
            {'find': 'rows', 'projection': {'a': {'$elemMatch': query}}},
            {'update': 'rows', 'updates': [{'q': {}, 'u': {'$pull': {'a': query}}}]},
            {'update': 'rows', 'updates': [{'q': {}, 'u': {'$set': {'a.$[i]': 1}}, 'arrayFilters': [{'i.x': 1, **query}]}]},
            {'update': 'rows', 'updates': [{'q': query, 'u': {'$unknown': {'r': 1}}}]},
        ])
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.query_expression_contexts
            raw = db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual = []
            for populated, command in product([False, True], cases):
                db.rows.delete_many({})
                if populated:
                    db.rows.insert_one({'_id': 1, 'a': [{'x': 1}]})
                if 'update' in command:
                    reply = outcome(db, command)
                else:
                    try:
                        reply = sorted(BSON.encode(value) for value in db.command(command)['cursor']['firstBatch'])
                    except OperationFailure as error:
                        reply = ('command_error', error.code)
                actual.append((reply, [value.raw for value in raw.find({})]))
            if expected is not None:
                differences = [(i, cases[i % len(cases)], a, b) for i, (a, b) in enumerate(zip(actual, expected)) if a != b]
                assert not differences, (len(differences), differences[:12])
            expected = actual
    return len(actual)


def upsert_creation_cases(addresses, client):
    queries = [{}, {'$expr': True}, {'$expr': {'$unknown': 1}}, {'$bad': 1},
               {'a': {'$regex': '['}}, {'a': 1, 'a.b': 2},
               {'a': {'$elemMatch': {'x': 1, '$expr': True}}},
               {'a': {'$elemMatch': {'$expr': True}}}]
    updates = [{'$set': {'a': 1}}, {'$bad': {'a': 1}}, {'$set': {'a..b': 1}},
               [{'$set': {'a': 1}}], [], [{}], [{'$bad': {}}],
               [{'$set': {'a': {'$unknown': 1}}}], [{'$set': {'a': {'$slice': [1, 1]}}}], {'_id': []}]
    cases = [[{'q': {'_id': 1, **query}, 'u': update, 'upsert': upsert}]
             for query, update, upsert in product(queries, updates, [False, True])]
    for value in [None, 1, [None]]:
        cases.append([{'q': {'_id': 1}, 'u': value, 'upsert': True}])
        cases.append([{'q': {'_id': 1}, 'u': {'$set': {'a': 1}}, 'upsert': True},
                      {'q': {'_id': 2}, 'u': value, 'upsert': True}])
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.upsert_creation_compatibility
            raw = db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual = []
            for statements, ordered in product(cases, [True, False]):
                db.rows.drop()
                reply = outcome(db, {'update': 'rows', 'updates': statements, 'ordered': ordered})
                actual.append((reply, db.list_collection_names(), [row.raw for row in raw.find({}).sort('_id')]))
            if expected is not None:
                differences = [(i, cases[i // 2], a, b) for i, (a, b) in enumerate(zip(actual, expected)) if a != b]
                assert not differences, (len(differences), differences[:12])
            expected = actual
    return len(actual)


def expression_execution_cases(addresses, client):
    queries = [
        {'$expr': {'$eq': [{'$slice': ['$a', 1]}, [1]]}},
        {'$expr': {'$cond': [{'$eq': ['$_id', 2]}, {'$slice': ['$a', 1]}, True]}},
        {'$expr': {'$eq': ['$missing', None]}},
        {'$or': [{'$expr': False}, {'a': 1}]},
        {'$or': [{'$expr': True}, {'a': 1}]},
        {'$and': [{'$expr': True}, {'a': 1}]},
        {'$and': [{'a': 1}, {'$expr': False}]},
        {'$nor': [{'$expr': False}, {'a': 2}]},
    ]
    source = [{'_id': 1, 'a': [1, 2]}, {'_id': 2, 'a': 1}, {'_id': 3, 'a': [3, 1]}]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_execution
            raw = db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual = []
            for query, ordered in product(queries, [True, False]):
                db.rows.delete_many({})
                db.rows.insert_many(source)
                update = outcome(db, {'update': 'rows', 'ordered': ordered, 'updates': [
                    {'q': query, 'u': [{'$set': {'picked': True}}], 'multi': True},
                    {'q': {}, 'u': {'$set': {'after': True}}, 'multi': True}]})
                actual.append((update, [row.raw for row in raw.find({}).sort('_id')]))
                deleted = outcome(db, {'delete': 'rows', 'deletes': [{'q': query, 'limit': 0}]})
                actual.append((deleted, [row.raw for row in raw.find({}).sort('_id')]))
            for query, batch_size, projection, direction, natural in product(
                queries, [0, 1], [{'_id': 1}, {'a.$': 1}], [1, -1], [False, True],
            ):
                db.rows.delete_many({})
                db.rows.insert_many(source)
                cursor, replies = None, []
                try:
                    cursor = db.command({'find': 'rows', 'filter': query, 'projection': projection,
                                         'sort': {'_id': direction}, 'batchSize': batch_size,
                                         **({'hint': {'$natural': 1}} if natural else {})})['cursor']
                    replies.extend(BSON.encode(row) for row in cursor['firstBatch'])
                    while cursor['id']:
                        cursor = db.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})['cursor']
                        replies.extend(BSON.encode(row) for row in cursor['nextBatch'])
                except OperationFailure as error:
                    replies.append(('command_error', error.code))
                    if cursor and cursor['id']:
                        try:
                            db.command({'getMore': cursor['id'], 'collection': 'rows'})
                        except OperationFailure as closed:
                            replies.append(('closed', closed.code))
                        else:
                            raise AssertionError('failed expression left a live cursor')
                actual.append(replies)
            # Parse filter and projection before optimizing either expression.
            for expression, projection in product(
                [{'$slice': [1, 1]}, {'$unknown': 1}, '$a'],
                [{'r': {'$unknown': 1}}, {'a': 1, 'b': 0}, {'r': {'$slice': [[1], 'bad']}}],
            ):
                try:
                    result = db.command({'find': 'rows', 'filter': {'$expr': expression}, 'projection': projection})
                except OperationFailure as error:
                    result = ('command_error', error.code)
                actual.append(result)
            # A filter may reduce a large intermediate array to one Boolean.
            db.rows.delete_many({})
            db.rows.insert_one({'_id': 1, 'a': 'x' * (8 * 1024 * 1024)})
            for expression in [['$a'] * 3, {'$eq': [['$a'] * 3, ['$a'] * 3]}]:
                actual.append([row.raw for row in raw.find({'$expr': expression}, {'_id': 1})])
            if expected is not None:
                differences = [(i, a, b) for i, (a, b) in enumerate(zip(actual, expected)) if a != b]
                assert not differences, (len(differences), differences[:12])
            expected = actual
    return len(actual)


def expression_clock_cases(addresses, client):
    for address in addresses:
        with client(address) as connection:
            db = connection.expression_clocks
            db.clock.insert_one({'_id': 1})
            db.clock.update_one({}, {'$currentDate': {'tick': {'$type': 'timestamp'}}})
            initial = db.clock.find_one({})['tick']
            db.rows.insert_many([{'_id': i, 'expected': initial} for i in range(3)])
            query = {'$expr': {'$eq': ['$$CLUSTER_TIME', '$expected']}}
            cursor = db.command({'find': 'rows', 'filter': query,
                                 'projection': {'now': '$$NOW', 'clock': '$$CLUSTER_TIME'},
                                 'batchSize': 1})['cursor']
            first = cursor['firstBatch'][0]
            db.clock.update_one({}, {'$currentDate': {'tick': {'$type': 'timestamp'}}})
            rows = cursor['firstBatch']
            while cursor['id']:
                cursor = db.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})['cursor']
                rows.extend(cursor['nextBatch'])
            assert len(rows) == 3 and all(row['clock'] == initial and row['now'] == first['now'] for row in rows)
            current = db.clock.find_one({})['tick']
            reply = db.command({'update': 'rows', 'updates': [{
                'q': {'$expr': {'$eq': ['$$CLUSTER_TIME', current]}},
                'u': [{'$set': {'clock': '$$CLUSTER_TIME', 'now': '$$NOW'}}], 'multi': True,
            }]})
            assert reply['n'] == 3 and reply['nModified'] == 3
            rows = list(db.rows.find({}))
            assert all(row['clock'] == current and row['now'] == rows[0]['now'] for row in rows)
    return 2


def delete_staging_cases(addresses, client):
    sources = []
    for count in [1, 9, 10, 11, 19, 20, 21]:
        sources.append([{'_id': i, 'a': [1]} for i in range(count)] + [{'_id': count, 'a': 1}])
    for size in [2 * 1024 * 1024 - 145, 2 * 1024 * 1024 - 144, 2 * 1024 * 1024 - 143]:
        row = {'_id': 0, 'a': [1], 'payload': ''}
        row['payload'] = 'x' * (size - len(BSON.encode(row)))
        sources.append([row, {'_id': 1, 'a': 1}])
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection.expression_delete_staging
            actual = []
            for rows, ordered, limit in product(sources, [True, False], [0, 1]):
                db.rows.delete_many({})
                db.rows.insert_many(rows + [{'_id': 999, 'a': 1}])
                reply = outcome(db, {'delete': 'rows', 'ordered': ordered, 'deletes': [
                    {'q': {'$expr': {'$slice': ['$a', 1]}}, 'limit': limit},
                    {'q': {'_id': 999}, 'limit': 1},
                ]})
                actual.append((reply, [row['_id'] for row in db.rows.find({}).sort('_id')]))
            if expected is not None:
                differences = [(i, a, b) for i, (a, b) in enumerate(zip(actual, expected)) if a != b]
                assert not differences, (len(differences), differences)
            expected = actual
    return len(actual)
