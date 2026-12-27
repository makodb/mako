"""OR branch order, live record identity, pagination and spill-sized histories."""
from itertools import product
from hashlib import sha256

from bson import BSON
from aggregate_cases import compare, reply
from cursor_batch_cases import continuation, trace


def matches(query, identifier):
    """Independent evaluator for this matrix's numeric range predicates."""
    if '$or' in query:
        return any(matches(child, identifier) for child in query['$or'])
    if '$and' in query:
        return all(matches(child, identifier) for child in query['$and'])
    return all({'$gt': identifier > bound, '$gte': identifier >= bound,
                '$lt': identifier < bound, '$lte': identifier <= bound,
                '$ne': identifier != bound, '$exists': bool(bound)}[operator]
               for operator, bound in query['_id'].items())


def natural_pagination(db, opening, wanted):
    result = reply(db, opening)
    batches, documents = [], []
    while result[0] == 'ok':
        _, cursor, rows = result
        documents.extend(rows)
        batches.append((bool(cursor['id']), len(rows)))
        if not cursor['id']: break
        result = reply(db, continuation(cursor, 1))
    assert result[0] == 'ok', (opening, result)
    assert [BSON.encode(row) for row in documents] == [BSON.encode(row) for row in wanted], \
        (opening, documents, wanted)
    return batches


def queries():
    pairs = [
        [{'_id': {'$gte': 4, '$lt': 6}}, {'_id': {'$gt': 6, '$lt': 10}}],
        [{'_id': {'$gte': 1, '$lt': 8}}, {'_id': {'$gte': 4, '$lt': 10}}],
        [{'_id': {'$gte': 4, '$lt': 10}}, {'_id': {'$gt': 4, '$lte': 8}}],
    ]
    result = [{'$or': list(order)} for pair in pairs for order in [pair, list(reversed(pair))]]
    for pair in pairs[:2]:
        result += [{'$or': [{'$or': pair}, {'_id': {'$gte': 1, '$lt': 3}}]},
                   {'$or': [pair[0], {'$or': [pair[1], {'_id': {'$gte': 1, '$lt': 3}}]}]}]
    result += [{'$or': [{'_id': {'$gte': 4, '$lt': 6}}, {'_id': {'$gte': 4, '$lt': 6}}]},
               {'$or': [{'$and': [{'_id': {'$gte': 4}}, {'_id': {'$lt': 6}}]}, pairs[0][1]]}]
    for redundant in [{'_id': {'$lt': 6, '$gte': 4}},
                      {'$and': [{'_id': {'$gte': 4}}, {'_id': {'$lt': 6}}]},
                      {'_id': {'$gte': 4.0, '$lt': 6.0}},
                      {'_id': {'$gte': 4, '$lt': 6, '$ne': 7}},
                      {'_id': {'$gte': 4, '$lt': 6, '$exists': True}}]:
        result.append({'$or': [pairs[0][0], redundant]})
    return result


def command(query, kind, first, sort=None, hint=None, skip=0, limit=None, projection=None):
    if kind == 'find':
        result = {'find': 'rows', 'filter': query, 'batchSize': first}
        if sort is not None: result['sort'] = sort
        if skip: result['skip'] = skip
        if limit is not None: result['limit'] = limit
        if projection is not None: result['projection'] = projection
    else:
        pipeline = [{'$match': query}]
        if sort is not None: pipeline.append({'$sort': sort})
        if skip: pipeline.append({'$skip': skip})
        if limit is not None: pipeline.append({'$limit': limit})
        if projection is not None: pipeline.append({'$project': projection})
        result = {'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {'batchSize': first}}
    if hint is not None: result['hint'] = hint
    return result


def or_mutations(addresses, client):
    cases = list(product(queries(), ['find', 'aggregate'], [None, {'_id': 1}, {'_id': -1}],
                         [None, '_id_', {'$natural': 1}], [0, 1], ['insert', 'update', 'replace', 'replace_returned']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for i, (query, kind, sort, hint, first, action) in enumerate(cases):
                db = connection[f'identifier_or_mutations_{i}']
                db.rows.insert_many([{'_id': n, 'value': 'before'} for n in [1, 5, 9]])
                result = reply(db, command(query, kind, first, sort, hint))
                natural = sort is None and hint == {'$natural': 1}
                if natural:
                    # Natural order is internal to each storage engine. Compare
                    # the OR cursor with a separately expressed scan on the same
                    # collection, opened before the same interleaved mutation.
                    control_query = {'_id': {'$in': [n for n in range(1, 12) if matches(query, n)]}}
                    control = reply(db, command(control_query, kind, first, hint=hint))
                observed, documents, changed = [], [], False
                while result[0] == 'ok':
                    _, cursor, rows = result
                    if natural:
                        assert control[0] == 'ok', control
                        assert (bool(cursor['id']), rows) == (bool(control[1]['id']), control[2]), \
                            (cases[i], result, control)
                    encoded = [BSON.encode(row) for row in rows]
                    observed.append((bool(cursor['id']), encoded if sort else len(rows)))
                    documents.extend(encoded)
                    if not cursor['id']: break
                    if not changed:
                        if action == 'insert':
                            db.rows.insert_many([{'_id': n, 'value': 'inserted'} for n in [4, 7, 8, 11]])
                        elif action == 'update':
                            db.rows.update_many({}, {'$set': {'value': 'updated'}})
                        else:
                            target = rows[0]['_id'] if action == 'replace_returned' and rows else 5
                            db.rows.delete_one({'_id': target})
                            db.rows.insert_one({'_id': target, 'value': 'recreated'})
                        changed = True
                    result = reply(db, continuation(cursor, 1))
                    if natural: control = reply(db, continuation(control[1], 1))
                if result[0] == 'error': observed.append(result)
                if natural: assert result[0] == 'ok', result
                if sort is None: observed.append(sorted(documents))
                actual.append('natural scan control passed' if natural else observed)
            compare(actual, expected, cases)
            expected = actual
    print(f'or_mutations: {len(cases)} reference/control comparisons passed', flush=True)
    return len(cases)


def or_pagination(addresses, client):
    cases = list(product(queries()[:3], ['find', 'aggregate'],
                         [None, {'_id': 1}, {'rank': 1}], [None, '_id_', {'$natural': 1}],
                         [0, 1], [0, 1, 3], [None, 2], [None, {'_id': 0, 'copy': '$_id'}]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.identifier_or_pagination
            db.rows.insert_many([{'_id': n, 'rank': 20-n} for n in [9, 1, 5, 7, 4, 8, 11]])
            baseline = list(db.rows.find({}).hint({'$natural': 1}))
            actual = []
            for query, kind, sort, hint, first, skip, limit, projection in cases:
                opening = command(query, kind, first, sort, hint, skip, limit, projection)
                if sort is None and hint == {'$natural': 1}:
                    wanted = [row for row in baseline if matches(query, row['_id'])][skip:]
                    if limit is not None: wanted = wanted[:limit]
                    if projection is not None: wanted = [{'copy': row['_id']} for row in wanted]
                    actual.append(natural_pagination(db, opening, wanted))
                else:
                    actual.append(trace(db, opening, 1, unordered=sort is None))
            compare(actual, expected, cases)
            expected = actual
    print(f'or_pagination: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)


def or_spilled_history(addresses, client):
    cases = list(product(['find', 'aggregate'], [False, True], [False, True]))
    prefix = 'x' * 40000
    values = [prefix + f'{i:04}' for i in range(300)]
    query = {'$or': [{'_id': {'$gte': values[0], '$lt': values[250]}},
                     {'_id': {'$gte': values[100], '$lte': values[299]}}]}
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=120000) as connection:
            actual = []
            for i, (kind, disk, replace) in enumerate(cases):
                db = connection[f'identifier_or_spill_{i}']
                db.rows.insert_many([{'_id': value, 'ordinal': n} for n, value in enumerate(values)])
                opening = command(query, kind, 240)
                opening['allowDiskUse'] = disk
                result = reply(db, opening)
                observed, changed = [], False
                while result[0] == 'ok':
                    _, cursor, rows = result
                    observed.append((bool(cursor['id']), [sha256(BSON.encode(row)).hexdigest() for row in rows]))
                    if not cursor['id']: break
                    if replace and not changed:
                        db.rows.delete_one({'_id': values[200]})
                        db.rows.insert_one({'_id': values[200], 'ordinal': -1})
                        changed = True
                    result = reply(db, continuation(cursor, 60))
                if result[0] == 'error': observed.append(result)
                actual.append(observed)
            compare(actual, expected, cases)
            expected = actual
    print(f'or_spilled_history: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)


def identifier_or_cases(addresses, client):
    return sum(run(addresses, client) for run in [or_mutations, or_pagination, or_spilled_history])
