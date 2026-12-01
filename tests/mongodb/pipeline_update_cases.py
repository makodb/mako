"""Update pipeline stages, expression snapshots, stored BSON and atomic failures."""
from itertools import product
from datetime import datetime, timezone

from bson import BSON, Binary, Regex
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from update_cases import outcome, normalize_inferred_roots


def pipeline_update_cases(addresses, client):
    cases = []
    def add(row, pipeline, query=None, **options):
        cases.append(([] if row is None else [row],
                      [{'q': {} if query is None else query, 'u': pipeline, **options}], True))
    rows = [None, {'_id': 1}, {'_id': 1, 'a': 1, 'b': 2},
            {'_id': 1, 'a': {'x': 1, 'y': 2}, 'b': [1, 2, 3]},
            {'_id': 1, 'a': [{'x': 1, 'y': 2}, 1, [{'x': 2}], []], 'b': 3},
            {'_id': 1, 'a': []}, {'_id': 1, 'a': {'0': 2, 'x': {'y': 1}}},
            {'_id': {'x': 1}, 'a': None}, {'_id': 1, '$bad': 1, 'a': 1}]
    values = [0, 1, True, False, None, {}, {'x': 1}, {'x': 0}, {'x': '$b'},
              {'x': '$$REMOVE'}, {'x': {}}, {'$literal': {'x': 1}}, [], ['$b', '$missing'],
              '$a.x', '$b', '$$ROOT', '$$CURRENT.a', '$$REMOVE', {'$slice': ['$b', 1]},
              {'x': {'$literal': 1}, 'y': '$b'}]
    for row, stage, path, value in product(rows, ['$set', '$addFields', '$project'],
                                          ['a', 'a.x', 'a.0', '_id.x', 'missing'], values):
        add(row, [{stage: {path: value}}])
    pipelines = [[], [{}], [1], [None], [{'$set': {}, '$unset': 'a'}], [{'$unknownStage': {}}],
                 [{'$set': {'a': '$b', 'b': '$a'}}],
                 [{'$set': {'a': 1}}, {'$addFields': {'b': '$a'}}],
                 [{'$set': {'_id': 2}}, {'$set': {'_id': 1}}],
                 [{'$set': {'_id': 2}}, {'$unset': '_id'}],
                 [{'$unset': '_id'}, {'$set': {'previous': '$_id'}}],
                 [{'$replaceWith': '$$ROOT'}], [{'$replaceWith': '$a'}],
                 [{'$replaceWith': {}}], [{'$replaceWith': None}], [{'$replaceWith': 1}],
                 [{'$replaceRoot': {'newRoot': {'value': '$a'}}}],
                 [{'$replaceWith': {'$literal': {'$bad': 1}}}],
                 [{'$project': {'a': 1}}], [{'$project': {'a': 0}}],
                 [{'$project': {'a': '$b', '_id': 0}}],
                 [{'$match': {}}], [{'$sort': {'a': 1}}]]
    for value in [None, [], 1, 'x', {}, {'newRoot': {}}, {'newRoot': {}, 'bad': 1}]:
        pipelines.append([{'$replaceRoot': value}])
    for value in ['a', ['a', 'b'], [], None, 1, ['a', 1], {}, ['a', 'a'],
                  ['a', 'a.x'], ['a.x', 'a'], 'a.x', 'a.0', 'a.$', '$bad']:
        pipelines.append([{'$unset': value}])
    for stage in ['$set', '$addFields', '$project']:
        for spec in [{}, None, 1, [], {'': 1}, {'a..x': 1}, {'a.': 1}, {'a.$': 1},
                     {'a.$[]': 1}, {'a': 1, 'a.x': 2}, {'a.x': 1, 'a': 2},
                     {'a': 0, 'b': 1}, {'a': 1, 'b': 0}, {'a': 0, 'b': '$a'},
                     {'a': {'$elemMatch': {'x': 1}}}, {'a': {'$unknownExpression': 1}},
                     {'a': {'$literal': 1, '$const': 2}}, {'a': {'$slice': 1}},
                     {'a': {'$slice': [1, 0]}}, {'a': {'$slice': ['$a', 0, -1]}},
                     {'_id': 0, 'a': 1}, {'_id': 1.0}, {'_id': {'$literal': 1.0}},
                     {'a': {'$literal': Binary(b'abc')}}, {'a': {'$const': Regex('x', 'mi')}}]:
            pipelines.append([{stage: spec}])
    for field in ['$ref', '$id', '$db', '$sortKey', '$recordId', '$searchScore', '$textScore', '$bad']:
        for stage, path in product(['$set', '$project'], [field, 'a.' + field]):
            pipelines.append([{stage: {path: 1}}])
    for value in ['$$SEARCH_META', '$$USER_ROLES', '$$USER_ROLES.x',
                  '$$REMOVE.x', '$$NOW.x', '$$ROOT.', '$$CURRENT.', '$$NOW.', '$$.x', '$$1', '$$é', '$$this']:
        pipelines.append([{'$set': {'a': value}}])
    for row, pipeline in product(rows, pipelines):
        add(row, pipeline)
    for query, pipeline in product([{'_id': 1}, {'_id.x': 1}, {'_id': 1, 'a': [1, 2]},
                                     {'_id': 1, 'a': 1, 'b.x': 2}],
                                    [[], [{'$set': {'c': 3}}], [{'$unset': '_id'}],
                                     [{'$replaceWith': {}}], [{'$set': {'_id': 1.0}}]]):
        add(None, pipeline, query, upsert=True)
    for filters, pipeline in product([None, [], [None], [{}], [{'i': 1}], [{'$expr': True}]],
                                    [[], [{}], [{'$set': {'a': 1}}]]):
        add({'_id': 1}, pipeline, arrayFilters=filters)
    for ordered, pipeline in product([True, False], pipelines):
        cases.append(([{'_id': 1, 'a': [1, 2]}, {'_id': 2, 'a': {'x': 1}}, {'_id': 3, 'a': None}],
                      [{'q': {}, 'u': {'$set': {'before': 1}}, 'multi': True},
                       {'q': {}, 'u': pipeline, 'multi': True},
                       {'q': {}, 'u': [{'$set': {'after': 1}}], 'multi': True}], ordered))
    for ordered in [True, False]:
        for middle in [
            [{'q': {}, 'u': [{}]}, {'q': {}, 'u': [{'$unknownStage': {}}]}],
            [{'q': {}, 'u': [{'$unknownStage': {}}]}, {'q': {}, 'u': [{}]}],
            [{'q': {}, 'u': {'$bad': {}}}, {'q': {}, 'u': [{}]}],
            [{'q': {}, 'u': [{}]}, {'q': {}, 'u': {'$bad': {}}}],
            [{'q': {}, 'u': [{}], 'arrayFilters': [{'$expr': True}]}],
        ]:
            cases.append(([{'_id': 1}], [{'q': {}, 'u': {'$set': {'before': 1}}}] + middle +
                          [{'q': {}, 'u': {'$set': {'after': 1}}}], ordered))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.pipeline_compatibility
            raw = database.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual, differences = [], []
            for index, (source, statements, ordered) in enumerate(cases):
                database.rows.delete_many({})
                if source: database.rows.insert_many(source)
                reply = outcome(database, {'update': 'rows', 'updates': statements, 'ordered': ordered})
                stored = list(raw.find({}).sort('_id'))
                seed = {name.split('.')[0] for name in statements[0]['q']} - {'_id'} if statements[0].get('upsert') else set()
                result = reply, [BSON.encode(normalize_inferred_roots(row, seed)) if seed else row.raw for row in stored]
                if expected is not None and result != expected[index]:
                    differences.append((index, source, statements, result, expected[index]))
                actual.append(result)
            assert not differences, (len(differences), differences[:20])
            expected = actual
    return len(cases) + pipeline_boundary_cases(addresses, client) + pipeline_clock_cases(addresses, client)


def pipeline_boundary_cases(addresses, client):
    expected = None
    payload = 'p' * (8 * 1024 * 1024)
    source = {'_id': 1, 'payload': payload}
    cases = []
    for shape, copies, shrink in product(['array', 'object'], [3, 9, 16], [True, False]):
        value = ['$payload'] * copies if shape == 'array' else {str(i): '$payload' for i in range(copies)}
        pipeline = [{'$set': {'a': value}}] + ([{'$unset': 'a'}] if shrink else [])
        cases.append((source, pipeline))
    for depth, shrink in product([128, 179, 180, 999, 1000, 1001], [True, False]):
        cases.append(({'_id': 1}, [{'$replaceWith': {'a': '$$ROOT'}}] * depth + ([{'$replaceWith': {}}] if shrink else [])))
    # Arrays enforce a logical memory budget even when their payloads are
    # shared and a later stage would remove the intermediate value.
    for depth in [24, 25, 80]:
        cases.append(({'_id': 1, 'a': 0}, [{'$set': {'a': ['$a', '$a']}}] * depth + [{'$unset': 'a'}]))
    # Objects can exceed the serialized-size counter without materializing.
    cases.append(({'_id': 1, 'a': 0}, [{'$set': {'a': {'left': '$a', 'right': '$a'}}}] * 80 + [{'$unset': 'a'}]))
    # A dotted stage must traverse nested arrays. Shared subtrees are transformed
    # once per projection node, avoiding exponential allocations on the Mako side.
    cases.append(({'_id': 1, 'a': {}}, [{'$set': {'a': ['$a', '$a']}}] * 16 +
                  [{'$set': {'a.x': 1}}, {'$unset': 'a'}]))
    maximum = {'_id': 1, 'payload': ''}
    maximum['payload'] = 'x' * (16 * 1024 * 1024 - len(BSON.encode(maximum)))
    cases.extend([(maximum, []), (maximum, [{'$set': {'a': 1}}]),
                  (maximum, [{'$unset': '_id'}]), (maximum, [{'$set': {'a': '$$ROOT'}}, {'$unset': 'a'}])])
    extra_overhead = len(BSON.encode({'extra': ''})) - 5
    for extra in [16384 - extra_overhead, 16385 - extra_overhead]:
        cases.append((maximum, [{'$set': {'extra': 'e' * extra}}]))
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=120000) as connection:
            database = connection.pipeline_boundaries
            raw = database.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual = []
            for index, (row, pipeline) in enumerate(cases):
                database.rows.delete_many({}); database.rows.insert_one(row)
                reply = outcome(database, {'update': 'rows', 'updates': [{'q': {}, 'u': pipeline}]})
                result = reply, [row.raw for row in raw.find({})]
                if expected is not None:
                    assert result == expected[index], (index, reply, expected[index][0])
                actual.append(result)
                if len(pipeline) == 179 and pipeline[-1] == {'$replaceWith': {'a': '$$ROOT'}}:
                    # 179 wrappers plus the source root: 180 levels.
                    # Exercise new connection workers as well as the long-lived
                    # fixture connection; thread-cache history must not change
                    # whether the deepest accepted document can be read.
                    for _ in range(3):
                        with client(address) as fresh:
                            deep = fresh.pipeline_boundaries.rows.with_options(
                                codec_options=CodecOptions(document_class=RawBSONDocument))
                            assert [row.raw for row in deep.find({})] == result[1]
            expected = actual
    return len(cases) + 3


def pipeline_clock_cases(addresses, client):
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.pipeline_clocks
            database.rows.insert_many([{'_id': i} for i in range(10)])
            before = datetime.now(timezone.utc).replace(tzinfo=None)
            reply = database.command({'update': 'rows', 'updates': [{'q': {}, 'multi': True, 'u': [
                {'$set': {'a': '$$NOW', 'b': '$$NOW'}}, {'$set': {'c': '$$NOW'}}]}]})
            after = datetime.now(timezone.utc).replace(tzinfo=None)
            assert reply['n'] == reply['nModified'] == 10
            dates = set()
            for row in database.rows.find({}):
                assert row['a'] == row['b'] == row['c']
                assert before.replace(microsecond=before.microsecond // 1000 * 1000) <= row['a'] <= after
                dates.add(row['a'])
            assert len(dates) == 1
            database.clock.insert_one({'_id': 1})
            def tick():
                database.clock.update_one({}, {'$currentDate': {'t': {'$type': 'timestamp'}}})
                return database.clock.find_one({})['t']
            stamp = tick()
            reply = database.command({'update': 'rows', 'updates': [{'q': {}, 'multi': True, 'u': [
                {'$set': {'t': '$$CLUSTER_TIME', 'missing': '$$CLUSTER_TIME.x'}},
                {'$set': {'u': '$$CLUSTER_TIME'}}]}]})
            assert reply['n'] == reply['nModified'] == 10
            for row in database.rows.find({}):
                assert row['t'] == row['u'] == stamp and 'missing' not in row
            cursor = database.command({'find': 'rows', 'projection': {'seen': '$$CLUSTER_TIME'}, 'batchSize': 1})['cursor']
            assert cursor['firstBatch'][0]['seen'] == stamp
            newer = tick()
            assert newer > stamp
            if newer.time == stamp.time: assert newer.inc == stamp.inc + 1
            while cursor['id']:
                cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 2})['cursor']
                assert all(row['seen'] == stamp for row in cursor['nextBatch'])
    return 3


def pipeline_cold_clock_cases(addresses, client):
    # Must run before any timestamp-generating workload initializes the clock.
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.pipeline_cold_clock
            db.rows.insert_one({'_id': 1})
            assert outcome(db, {'update': 'missing', 'updates': [{'q': {}, 'u': [
                {'$set': {'t': '$$CLUSTER_TIME'}}]}]}) == {'ok': 1.0, 'n': 0, 'nModified': 0}
            reply = outcome(db, {'update': 'rows', 'updates': [{'q': {}, 'u': [
                {'$set': {'t': '$$CLUSTER_TIME'}}]}]})
            assert reply.get('writeErrors') == [{'index': 0, 'code': 51144}], reply
            assert db.rows.find_one({}) == {'_id': 1}
    return 2
