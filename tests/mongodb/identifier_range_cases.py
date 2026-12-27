"""Typed identifier range plans across cursor executors and forced scan orders."""
from itertools import product, permutations
from datetime import datetime, timezone
from bson import MinKey, MaxKey, Decimal128, Binary, Code, ObjectId, Timestamp, Regex
from aggregate_cases import compare
from cursor_batch_cases import trace


def fixtures():
    values=[None,MinKey(),MaxKey(),-2,0,2,float('nan'),float('-inf'),float('inf'),'', 'a','b','ab',{}, {'a':1}, {'a':[1]}, Binary(b'x'),False,True,Timestamp(1,2),datetime(2020,1,1,tzinfo=timezone.utc),Code('a'),Code('a',scope={'b':1}),ObjectId('00112233445566778899aabb')]
    operands=values+[[],[0],[None],[[0]],Regex('a'),Decimal128('NaN')]
    queries=[{'_id':{op:v}} for op,v in product(['$eq','$lt','$lte','$gt','$gte','$ne'],operands)]
    queries += [{'_id':{'$type':t}} for t in ['number','double','int','long','decimal','string','symbol','object','array','undefined','null','bool','date','timestamp','binData','objectId','regex','dbPointer','javascript','javascriptWithScope','minKey','maxKey']]
    queries += [{'_id': {'$in':v}} for v in [[],[0,2,0],['a','b'],[None,0,'a'],[[],None],[Regex('^a'),2],[MinKey(),MaxKey()]]]
    queries += [{'_id': {'$nin':v}} for v in [[],[0,2,0],['a','b'],[None,0,'a'],[[],None],[Regex('^a'),2],[MinKey(),MaxKey()]]]
    queries += [{'_id': {'$not':v}} for v in [{'$gt':0},{'$type':'number'},{'$exists':True},{'$exists':False},{'$regex':'^a'},{'$gt':0,'$lt':2}]]
    queries += [{'_id': {'$regex':pattern, '$options':options}} for pattern,options in product(['a','^a','^a.*','^a.*b'],['','i'])]
    queries += [{'_id': {'$exists':True}},{'_id':{'$exists':False}},{'_id':{'$mod':[2,0]}},{'_id':{'$bitsAllSet':1}},{'_id':{'$size':0}}]
    queries += [{'$and':[{'_id':{'$gt':0}},{'_id':{'$lt':2}}]}, {'$or':[{'_id':0},{'_id':2}]}, {'$or':[{'_id':0},{'ordinal':2}]}, {'$nor':[{'_id':0},{'_id':2}]}]
    queries += [{'$expr':{op:['$_id',v]}} for op,v in product(['$eq','$gt','$gte','$lt','$lte'],[0,None,MinKey(),MaxKey(),float('nan')])]
    return values, queries


def typed_ranges(addresses, client):
    values, queries = fixtures()
    cases = list(product(range(len(queries)), ['find', 'aggregate'], [None, {'_id': -1}],
                         [None, '_id_', {'$natural': 1}], [0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.identifier_range_cases
            db.command({'insert': 'rows', 'documents': [
                {'_id': value, 'ordinal': i, 'a': [1]} for i, value in enumerate(values)]})
            actual = []
            for index, kind, sort, hint, first in cases:
                query = queries[index]
                if kind == 'find':
                    command = {'find': 'rows', 'filter': query, 'batchSize': first}
                    if sort is not None: command['sort'] = sort
                else:
                    pipeline = [{'$match': query}]
                    if sort is not None: pipeline.append({'$sort': sort})
                    command = {'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {'batchSize': first}}
                if hint is not None: command['hint'] = hint
                actual.append(trace(db, command, 1, unordered=sort is None))
            labels = [(queries[index], kind, sort, hint, first) for index, kind, sort, hint, first in cases]
            compare(actual, expected, labels)
            expected = actual
    print(f'typed_ranges: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)


def regex_ranges(addresses, client):
    values = ['', 'a', 'ab', 'abc', 'b', 'foo', 'fo', 'é', 'él', 'e', '😀', '😀x',
              'ab\nz', '\na', 'b\na', 'a b', 'a#b', 'a|b', 'a.b', 'a\\b', 1]
    patterns = ['a', '^a', r'\Aa', '^a.*', '^a.*b', '^a+', '^ab?', '^ab*', '^a{0}',
                '^foo{0}', '^a{0,2}', '^é?', '^😀?', '^a|b', r'^a\|b', r'^a\\|b',
                r'^a\x62', r'^a\Q.b\E', r'^a\Q|b\E', r'^a\Q.b', '^a b', '^a#b',
                '^a[b]', '^a(b)', '^a(?=b)', '^a$', r'^a\.', r'^a\C', '^a\x00']
    cases = list(product(patterns, ['', 'i', 'm', 's', 'x', 'u'],
                         [None, '_id_', {'$natural': 1}], ['find', 'aggregate'], [0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.identifier_regex_ranges
            db.command({'insert': 'rows', 'documents': [{'_id': value} for value in values]})
            actual = []
            for pattern, flags, hint, kind, first in cases:
                query = {'_id': {'$regex': pattern, '$options': flags}}
                if kind == 'find':
                    command = {'find': 'rows', 'filter': query, 'sort': {'_id': 1}, 'batchSize': first}
                else:
                    command = {'aggregate': 'rows', 'pipeline': [{'$match': query}, {'$sort': {'_id': 1}}],
                               'cursor': {'batchSize': first}}
                if hint is not None: command['hint'] = hint
                actual.append(trace(db, command, 1))
            compare(actual, expected, cases)
            expected = actual
    print(f'regex_ranges: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)


def identifier_range_cases(addresses, client):
    return sum(run(addresses, client) for run in [typed_ranges, regex_ranges, range_errors, range_mutations, merged_range_mutations, range_empty_rewrites, range_pagination, range_large_keys])


def range_errors(addresses, client):
    filters = [{'_id': {'$in': []}}, {'_id': {'$gt': 50}}, {'_id': {'$gt': 5, '$lt': 1}},
               {'_id': 1}, {'_id': {'$in': [1, 2]}}, {'_id': {'$type': 'string'}},
               {'_id': {'$not': {'$gt': 1}}}, {'_id': {'$regex': '^a'}},
               {'_id': {'$gte': None}}, {'_id': {'$eq': [0]}}, {'$expr': False}]
    sorts = [None, {'_id': 1}, {'a': 1}, {'left': 1, 'right': 1}, {f'k{i}': 1 for i in range(33)}]
    cases = list(product(range(len(filters)), [False, True], sorts, [False, True],
                         [None, '_id_', {'$natural': 1}], ['find', 'aggregate'], [0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.identifier_range_errors
            db.command({'insert': 'rows', 'documents': [
                {'_id': value, 'a': [1] if value in [1, 2, 'a'] else 1, 'left': [1], 'right': [2]}
                for value in [0, 1, 2, 3, 'a', 'b', None]]})
            actual = []
            for index, expression, sort, project, hint, kind, first in cases:
                query = filters[index]
                if expression: query = {'$and': [query, {'$expr': {'$eq': [{'$size': '$a'}, 1]}}]}
                projection = {'_id': 1, 'size': {'$size': '$a'}}
                if kind == 'find':
                    command = {'find': 'rows', 'filter': query, 'batchSize': first}
                    if sort is not None: command['sort'] = sort
                    if project: command['projection'] = projection
                else:
                    pipeline = [{'$match': query}]
                    if sort is not None: pipeline.append({'$sort': sort})
                    if project: pipeline.append({'$project': projection})
                    command = {'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {'batchSize': first}}
                if hint is not None: command['hint'] = hint
                actual.append(trace(db, command, 1, unordered=sort is None or sort == {'a': 1}))
            compare(actual, expected, cases)
            expected = actual
    print(f'range_errors: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)


def range_mutations(addresses, client):
    filters = [{'_id': {'$gt': 3}}, {'_id': {'$in': [4, 5, 7, 8, 9]}},
               {'$or': [{'_id': {'$gte': 4, '$lt': 6}}, {'_id': {'$gt': 6, '$lt': 10}}]}]
    cases = list(product(filters, ['find', 'aggregate'], [1, -1], [None, '_id_'], [0, 1]))
    expected = None
    from aggregate_cases import reply
    from cursor_batch_cases import continuation
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for i, (query, kind, direction, hint, first) in enumerate(cases):
                db = connection[f'identifier_range_mutations_{i}']
                db.rows.insert_many([{'_id': n} for n in [1, 5, 9]])
                if kind == 'find':
                    command = {'find': 'rows', 'filter': query, 'sort': {'_id': direction}, 'batchSize': first}
                else:
                    command = {'aggregate': 'rows', 'pipeline': [{'$match': query}, {'$sort': {'_id': direction}}],
                               'cursor': {'batchSize': first}}
                if hint is not None: command['hint'] = hint
                result = reply(db, command)
                assert result[0] == 'ok'
                _, cursor, rows = result
                observed = [(bool(cursor['id']), [row['_id'] for row in rows])]
                db.rows.insert_many([{'_id': n} for n in [4, 7, 8, 11]])
                db.rows.delete_one({'_id': 5 if direction < 0 else 9})
                while cursor['id']:
                    result = reply(db, continuation(cursor, 1))
                    if result[0] == 'error': observed.append(result); break
                    _, cursor, rows = result
                    observed.append((bool(cursor['id']), [row['_id'] for row in rows]))
                actual.append(observed)
            compare(actual, expected, cases)
            expected = actual
    print(f'range_mutations: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)


def merged_range_mutations(addresses, client):
    from aggregate_cases import reply
    from cursor_batch_cases import continuation
    ranges = [
        [(4, 6), (7, 10)], [(1, 8), (4, 10)], [(4, 10), (5, 8)],
        [(1, 4), (7, 8)], [(4, 6), (4, 6)], [(1, 8), (4, 10), (7, 12)],
    ]
    orders = dict.fromkeys(order for intervals in ranges for order in permutations(intervals))
    queries = [{'$or': [{'_id': {'$gte': lower, '$lt': upper}} for lower, upper in intervals]}
               for intervals in orders]
    mixed = [
        [{'_id': {'$gte': 4, '$lt': 10}}, {'_id': {'$gt': 4, '$lte': 8}}],
        [{'_id': {'$gte': 5}}, {'_id': {'$gte': 4, '$lt': 8}}],
        [{'_id': {'$gte': 1, '$lt': 8}}, {'_id': 5}],
    ]
    queries += [{'$or': list(order)} for branches in mixed for order in permutations(branches)]
    cases = list(product(queries, ['find', 'aggregate'], [1, -1], [None, '_id_'],
                         [0, 1, 2], ['insert', 'delete', 'both', 'replace_same', 'replace_changed', 'update', 'delete_all']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for i, (query, kind, direction, hint, first, action) in enumerate(cases):
                db = connection[f'identifier_merge_lifetime_{i}']
                db.rows.insert_many([{'_id': n, 'value': 'before'} for n in [1, 5, 9]])
                if kind == 'find':
                    command = {'find': 'rows', 'filter': query, 'sort': {'_id': direction}, 'batchSize': first}
                else:
                    command = {'aggregate': 'rows', 'pipeline': [{'$match': query}, {'$sort': {'_id': direction}}],
                               'cursor': {'batchSize': first}}
                if hint is not None: command['hint'] = hint
                result = reply(db, command)
                assert result[0] == 'ok'
                _, cursor, rows = result
                observed = [(bool(cursor['id']), rows)]
                target = 9 if direction > 0 else 5
                if action in ['insert', 'both', 'replace_same', 'replace_changed']:
                    db.rows.insert_many([{'_id': n, 'value': 'inserted'} for n in [4, 7, 8, 11]])
                if action in ['delete', 'both', 'replace_same', 'replace_changed']:
                    db.rows.delete_one({'_id': target})
                if action.startswith('replace_'):
                    db.rows.insert_one({'_id': target, 'value': 'before' if action == 'replace_same' else 'recreated'})
                if action == 'update':
                    db.rows.update_many({}, {'$set': {'value': 'updated'}})
                if action == 'delete_all':
                    db.rows.delete_many({})
                    db.rows.insert_many([{'_id': n, 'value': 'recreated'} for n in [1, 5, 9]])
                while cursor['id']:
                    result = reply(db, continuation(cursor, 1))
                    if result[0] == 'error': observed.append(result); break
                    _, cursor, rows = result
                    observed.append((bool(cursor['id']), rows))
                actual.append(observed)
            compare(actual, expected, cases)
            expected = actual
    print(f'merged_range_mutations: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)


def range_empty_rewrites(addresses, client):
    empty = {'_id': {'$in': []}}
    false = {'$expr': False}
    true = {'$expr': True}
    filters = [empty, false, {'$and': [empty, false]}, {'$and': [false, empty]},
               {'$or': [empty, false]}, {'$or': [false, empty]},
               {'$and': [empty, true]}, {'$or': [empty, true]},
               {'$and': [{'$or': [empty, false]}, {'_id': 1}]},
               {'$or': [{'$and': [empty, false]}, {'_id': 1}]},
               {'$and': [{'_id': {'$gt': 3, '$lt': 1}}, false]},
               {'$or': [{'_id': {'$gt': 3, '$lt': 1}}, false]}]
    cases = list(product(filters, ['find', 'aggregate'], [None, {'left': 1, 'right': 1},
                         {f'k{i}': 1 for i in range(33)}], [0, 1], [None, '_id_', {'$natural': 1}]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.identifier_empty_rewrites
            db.rows.insert_one({'_id': 1, 'left': [1], 'right': [2]})
            actual = []
            for query, kind, sort, first, hint in cases:
                if kind == 'find':
                    command = {'find': 'rows', 'filter': query, 'batchSize': first}
                    if sort is not None: command['sort'] = sort
                else:
                    pipeline = [{'$match': query}]
                    if sort is not None: pipeline.append({'$sort': sort})
                    command = {'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {'batchSize': first}}
                if hint is not None: command['hint'] = hint
                actual.append(trace(db, command, 1))
            compare(actual, expected, cases)
            expected = actual
    print(f'range_empty_rewrites: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)


def range_pagination(addresses, client):
    queries = [{'_id': {'$gt': 0, '$lt': 10}},
               {'$or': [{'_id': {'$gte': 4, '$lt': 6}}, {'_id': {'$gte': 7, '$lt': 10}}]},
               {'$or': [{'_id': {'$gte': 1, '$lt': 8}}, {'_id': {'$gte': 4, '$lt': 10}}]}]
    cases = list(product(queries, ['find', 'aggregate'], [1, -1], [None, {'_id': 0, 'copy': '$_id'}],
                         [0, 1, 4], [None, 2], [None, '_id_', {'$natural': 1}], [0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.identifier_range_pagination
            db.rows.insert_many([{'_id': i, 'value': str(i)} for i in [9, 1, 5, 7, 4, 8, 11]])
            actual = []
            for query, kind, direction, projection, skip, limit, hint, first in cases:
                if kind == 'find':
                    command = {'find': 'rows', 'filter': query, 'sort': {'_id': direction},
                               'skip': skip, 'batchSize': first}
                    if projection is not None: command['projection'] = projection
                    if limit is not None: command['limit'] = limit
                else:
                    pipeline = [{'$match': query}, {'$sort': {'_id': direction}}]
                    if skip: pipeline.append({'$skip': skip})
                    if limit is not None: pipeline.append({'$limit': limit})
                    if projection is not None: pipeline.append({'$project': projection})
                    command = {'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {'batchSize': first}}
                if hint is not None: command['hint'] = hint
                actual.append(trace(db, command, 1))
            compare(actual, expected, cases)
            expected = actual
    print(f'range_pagination: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)


def range_large_keys(addresses, client):
    from aggregate_cases import reply
    from cursor_batch_cases import continuation
    from bson import BSON
    from hashlib import sha256
    cases = list(product([8193, 1024 * 1024 + 100], ['find', 'aggregate'], [1, -1], [0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=120000) as connection:
            actual = []
            for i, (size, kind, direction, first) in enumerate(cases):
                db = connection[f'identifier_range_large_keys_{i}']
                prefix = 'x' * size
                ids = [prefix + str(n) for n in range(4)]
                db.rows.insert_many([{'_id': value, 'value': 'before'} for value in ids])
                query = {'$or': [{'_id': {'$gte': ids[0], '$lt': ids[2]}},
                                 {'_id': {'$gte': ids[1], '$lt': ids[3]}}]}
                if kind == 'find':
                    command = {'find': 'rows', 'filter': query, 'sort': {'_id': direction}, 'batchSize': first}
                else:
                    command = {'aggregate': 'rows', 'pipeline': [{'$match': query}, {'$sort': {'_id': direction}}],
                               'cursor': {'batchSize': first}}
                result = reply(db, command)
                observed = []
                changed = False
                while result[0] == 'ok':
                    _, cursor, rows = result
                    observed.append((bool(cursor['id']), [sha256(BSON.encode(row)).hexdigest() for row in rows]))
                    if not cursor['id']: break
                    if not changed:
                        db.rows.update_many({}, {'$set': {'value': 'updated'}})
                        target = ids[2] if direction > 0 else ids[0]
                        db.rows.delete_one({'_id': target})
                        db.rows.insert_one({'_id': target, 'value': 'recreated'})
                        changed = True
                    result = reply(db, continuation(cursor, 1))
                if result[0] == 'error': observed.append(result)
                actual.append(observed)
            compare(actual, expected, cases)
            expected = actual
    print(f'range_large_keys: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)
