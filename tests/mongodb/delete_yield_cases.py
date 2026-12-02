"""Default-budget delete rechecks across timed transaction boundaries."""
from itertools import product

from bson import BSON
from aggregate_cases import compare


def predicate(match=True):
    expr = {'$isArray': {'$map': {'input': {'$range': [0, '$n']}, 'in': {'a': 1}}}}
    return {'$expr': expr if match else {'$not': [expr]}}


def outcome(db, command):
    reply = db.command(command)
    return {'n': reply['n'], 'errors': [(e['index'], e['code']) for e in reply.get('writeErrors', [])],
            'remaining': [row['_id'] for row in db.rows.find({}, {'_id': 1}).sort('_id')]}


def delete_yield_memory(addresses, client):
    # A planned whole scan charges 140 bytes per constant object. Rechecking
    # its original predicate charges 261. Bounded index filters charge 268.
    budget = 100 * 1024 * 1024
    lengths = [budget // cost + offset for cost, offset in product([140, 261, 268], [-1, 0, 1])]
    cases = list(product(lengths, [False, True], [0, 1], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.delete_yield_memory
            connection.drop_database(db.name)
            actual = []
            for length, bounded, limit, match in cases:
                db.rows.delete_many({})
                db.rows.insert_one({'_id': 0, 'n': length})
                query = predicate(match)
                if bounded:
                    query['_id'] = 0
                result = outcome(db, {'delete': 'rows', 'deletes': [{'q': query, 'limit': limit}]})
                cost = 268 if bounded else 261 if match and limit == 0 else 140
                error = length * cost > budget
                assert result == {'n': int(match and not error), 'errors': [(0, 146)] if error else [],
                                  'remaining': [0] if error or not match else []}, (length, bounded, limit, match, result)
                actual.append(result)
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def delete_yield_byte_cap(addresses, client):
    cases = list(product([-1, 0, 1], [0, 1], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.delete_yield_byte_cap
            connection.drop_database(db.name)
            actual = []
            for offset, limit, match in cases:
                row = {'_id': 0, 'n': 500000, 'padding': ''}
                row['padding'] = 'x' * (2 * 1024 * 1024 - 144 + offset - len(BSON.encode(row)))
                db.rows.delete_many({})
                db.rows.insert_one(row)
                result = outcome(db, {'delete': 'rows', 'deletes': [{'q': predicate(match), 'limit': limit}]})
                error = offset < 0 and limit == 0 and match
                assert result == {'n': int(match and not error), 'errors': [(0, 146)] if error else [],
                                  'remaining': [0] if error or not match else []}, (offset, limit, match, result)
                actual.append(result)
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def delete_yield_prior_commits(addresses, client):
    cases = list(product(['count', 'bytes'], [False, True], [500000, 800000]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.delete_yield_prior_commits
            connection.drop_database(db.name)
            actual = []
            for cap, ordered, length in cases:
                rows = ([{'_id': i, 'n': 1} for i in range(10)] if cap == 'count' else
                        [{'_id': 0, 'n': 500000, 'padding': 'x' * (2 * 1024 * 1024)}])
                rows += [{'_id': 100, 'n': length}, {'_id': 999, 'n': 1}]
                db.rows.delete_many({})
                db.rows.insert_many(rows)
                result = outcome(db, {'delete': 'rows', 'ordered': ordered, 'deletes': [
                    {'q': predicate(), 'limit': 0}, {'q': {'_id': 999}, 'limit': 1}]})
                assert result == {'n': int(not ordered), 'errors': [(0, 146)],
                                  'remaining': [100, 999] if ordered else [100]}, (cap, ordered, length, result)
                actual.append(result)
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)
