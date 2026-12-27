"""OR key filters, FETCH placement, outer predicates and owned merge heads."""
from hashlib import sha256
from itertools import groupby, product

from bson import BSON, Int64
from pymongo.errors import OperationFailure
from aggregate_cases import compare, reply
from cursor_batch_cases import continuation
from identifier_or_cases import command


def fixtures():
    left = {'_id': {'$gte': 4, '$lt': 6}}
    right = {'_id': {'$gt': 6, '$lt': 10}}
    wide = {'$gte': 4, '$lt': 10}
    numeric = [
        {'$or': [dict(left, flag=1), dict(right, flag=1)]},
        {'$or': [dict(left, flag=1), dict(right, flag=2)]},
        {'$or': [left, right], 'flag': 1},
        {'$or': [{'_id': 5, 'flag': 1}, {'_id': 9, 'flag': 2}]},
        {'$or': [dict(left, flag=1), dict(right, flag=77)]},
        {'$or': [{'_id': wide, 'flag': 1}, {'_id': wide, 'flag': 2}]},
        {'$or': [{'_id': dict(wide, **{'$type': 'int'})},
                 {'_id': dict(wide, **{'$type': 'double'})}]},
        {'$or': [{'_id': dict(wide, **{'$mod': [2, 0]})},
                 {'_id': dict(wide, **{'$mod': [2, 1]})}]},
        {'$or': [{'_id': dict(left['_id'], **{'$exists': True})}, right]},
        {'$or': [left, {'_id': dict(right['_id'], **{'$exists': True})}]},
        {'$or': [{'_id': dict(wide, **{'$bitsAllSet': 1})},
                 {'_id': dict(wide, **{'$bitsAllClear': 1})}]},
        {'$or': [{'_id': dict(left['_id'], **{'$bitsAllSet': 1})}, right]},
        {'$or': [{'_id': dict(left['_id'], **{'$type': 'int'})}, dict(right, flag=2)]},
        {'$or': [{'_id': dict(left['_id'], **{'$type': 'number'})}, dict(right, flag=2)]},
        {'$or': [dict(left, flag=1), dict(right, flag=2)], 'value': 'before'},
        {'$or': [dict(left, **{'$nor': [{'flag': 2}]}), dict(right, **{'$nor': [{'flag': 1}]})]},
        {'$or': [dict(left, tags={'$elemMatch': {'$gte': 1}}),
                 dict(right, tags={'$elemMatch': {'$lt': 3}})]},
        {'$or': [{'_id': wide, 'objects': {'$elemMatch': {'v': {'$gt': 0}}}},
                 {'_id': wide, 'objects': {'$elemMatch': {'v': {'$lt': 2}}}}]},
    ]
    initial = [1, 5, 9.0, Int64(13)]
    inserted = [4, 7.0, 8, 11]
    result = [(query, initial, inserted, [5, 9.0]) for query in numeric]
    for pattern in ['a', '^a', '^a.*', '^a[5-9]', 'b$', '^a5|b']:
        query = {'$or': [
            {'_id': {'$gte': 'a', '$lt': 'b', '$regex': pattern}},
            {'_id': {'$gte': 'a5', '$lt': 'c'}, 'flag': 2},
        ]}
        result.append((query, ['a1', 'a5', 'a9b', 'z'], ['a4', 'a7', 'a8b', 'b1'], ['a5', 'a9b']))
    return result


def branch_filter_mutations(addresses, client):
    cases = [case for case in product(range(len(fixtures())), ['find', 'aggregate'],
             [None, {'_id': 1}, {'_id': -1}, {'rank': 1}], [None, '_id_', {'$natural': 1}],
             [0, 1, 2], ['insert', 'update', 'replace_first', 'replace_second'])
             if case[2] is not None or case[3] != {'$natural': 1}]
    expected = None
    samples = fixtures()
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for index, (sample, kind, sort, hint, first, action) in enumerate(cases):
                query, initial, inserted, replacements = samples[sample]
                db = connection[f'branch_filter_mutations_{index}']
                db.rows.insert_many([{'_id': value, 'flag': 1 if n == 1 else 2,
                                      'rank': 20-n, 'value': 'before', 'tags': [n, 4-n],
                                      'objects': [{'v': n}]} for n, value in enumerate(initial)])
                result = reply(db, command(query, kind, first, sort, hint))
                observed, documents, changed = [], [], False
                while result[0] == 'ok':
                    _, cursor, rows = result
                    encoded = [BSON.encode(row) for row in rows]
                    observed.append((bool(cursor['id']), encoded if sort and '_id' not in sort else len(rows)))
                    documents.extend(encoded)
                    if not cursor['id']: break
                    if not changed:
                        if action == 'insert':
                            db.rows.insert_many([{'_id': value, 'flag': 1, 'rank': 10-n,
                                                  'value': 'inserted', 'tags': [n, 4-n],
                                                  'objects': [{'v': n}]} for n, value in enumerate(inserted)])
                        elif action == 'update':
                            db.rows.update_many({}, {'$set': {'flag': 2, 'value': 'updated'}})
                        else:
                            target = replacements[action == 'replace_second']
                            db.rows.delete_one({'_id': target})
                            db.rows.insert_one({'_id': target, 'flag': 2, 'rank': 1, 'value': 'recreated'})
                        changed = True
                    result = reply(db, continuation(cursor, 1))
                if result[0] == 'error': observed.append(result)
                if sort is None:
                    observed.append(sorted(documents))
                elif '_id' in sort:
                    # A cursor can retain an old row and later observe a new
                    # record with the same identifier. Equal sort keys have no
                    # guaranteed relative order, including across batches.
                    ordered = []
                    for _, tied in groupby(documents, lambda raw: BSON(raw).decode()['_id']):
                        ordered.extend(sorted(tied))
                    observed.append(ordered)
                actual.append(observed)
            compare(actual, expected, cases)
            expected = actual
    print(f'branch_filter_mutations: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)


def branch_owned_rows(addresses, client):
    cases = list(product(['find', 'aggregate'], [False, True], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=120000) as connection:
            actual = []
            for index, (kind, disk, replace) in enumerate(cases):
                db = connection[f'branch_owned_rows_{index}']
                db.rows.insert_many([{'_id': n, 'flag': n % 2, 'payload': str(n) * (3 * 1024 * 1024)}
                                     for n in range(5)])
                query = {'$or': [{'_id': n, 'flag': n % 2} for n in range(5)]}
                opening = command(query, kind, 1, {'_id': 1})
                opening['allowDiskUse'] = disk
                result = reply(db, opening)
                observed, changed = [], False
                while result[0] == 'ok':
                    _, cursor, rows = result
                    observed.append((bool(cursor['id']), [sha256(BSON.encode(row)).hexdigest() for row in rows]))
                    if not cursor['id']: break
                    if not changed:
                        db.rows.update_many({}, {'$set': {'payload': 'updated'}})
                        if replace:
                            db.rows.delete_one({'_id': 3})
                            db.rows.insert_one({'_id': 3, 'flag': 1, 'payload': 'recreated'})
                        changed = True
                    result = reply(db, continuation(cursor, 1))
                if result[0] == 'error': observed.append(result)
                actual.append(observed)
            compare(actual, expected, cases)
            expected = actual
    print(f'branch_owned_rows: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)


def branch_identifier_type_changes(addresses, client):
    left = {'_id': {'$gte': 4, '$lt': 6, '$type': 'int'}}
    right = {'_id': {'$gt': 6, '$lt': 10, '$type': 'int'}}
    union = {'$or': [left, right]}
    mixed = {'$or': [left, {'_id': dict(right['_id'], **{'$type': 'double'})}]}
    # Shared types under an outer AND can be hoisted into competing plans.
    # Those cases remain in the separate candidate-plan audit.
    queries = [union,
               {'$or': [left, {'_id': dict(right['_id'], **{'$type': 'double'})}]},
               {'$or': [left, dict(right, flag=2)]},
               dict(mixed, flag=2),
               {'_id': {'$gte': 4, '$lt': 10, '$type': 'int'}},
               {'$and': [mixed, {'value': 'before'}]}]
    cases = list(product(range(len(queries)), ['find', 'aggregate'],
                         [{'_id': 1}, {'_id': -1}, {'rank': 1}],
                         [None, '_id_', {'$natural': 1}], [0, 1, 2],
                         ['replace', 'set'], [5, 9]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for index, (sample, kind, sort, hint, first, action, target) in enumerate(cases):
                db = connection[f'branch_identifier_type_{index}']
                db.rows.insert_many([{'_id': n, 'rank': -n, 'flag': 1 if n == 5 else 2,
                                      'value': 'before'} for n in [1, 5, 9]])
                result = reply(db, command(queries[sample], kind, first, sort, hint))
                observed, changed = [], False
                while result[0] == 'ok':
                    _, cursor, rows = result
                    observed.append((bool(cursor['id']), [BSON.encode(row) for row in rows]))
                    if not cursor['id']: break
                    if not changed:
                        try:
                            if action == 'replace':
                                db.rows.replace_one({'_id': target},
                                                    {'_id': float(target), 'rank': -target,
                                                     'flag': 2, 'value': 'replaced'})
                            else:
                                db.rows.update_one({'_id': target},
                                                   {'$set': {'_id': float(target), 'value': 'updated'}})
                        except OperationFailure as error:
                            observed.append(('mutation_error', error.code))
                        changed = True
                    result = reply(db, continuation(cursor, 1))
                if result[0] == 'error': observed.append(result)
                actual.append(observed)
            compare(actual, expected, cases)
            expected = actual
    print(f'branch_identifier_type_changes: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)


def identifier_branch_filter_cases(addresses, client):
    return (branch_filter_mutations(addresses, client) + branch_owned_rows(addresses, client)
            + branch_identifier_type_changes(addresses, client))
