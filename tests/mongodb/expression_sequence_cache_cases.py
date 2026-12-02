"""Document allocation estimates freeze when first measured."""
from itertools import product

from aggregate_cases import compare
from group_n_cases import traced


def expression_sequence_cached_limits(addresses, client):
    # Stored {s: string} costs length+141; caching s costs 2*length+293.
    # Accesses after the first measurement retain that original estimate.
    limit = 2**31-1
    cases = list(product(['none', 'before', 'between'], [-1, 0, 1], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sequence_cached_limits
            connection.drop_database(db.name)
            actual, previous = [], None
            for cached, offset, batch in cases:
                base, coefficient = (128*293, 256) if cached == 'before' else (128*141, 128)
                length = (limit-base-200)//coefficient
                padding = limit-(coefficient*length+base)-40
                if cached != previous:
                    db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': {'s': 'x'*length}})
                    previous = cached
                condition = {'$eq': ['$v.s', '']} if cached == 'between' else {'$eq': ['$_id', -1]}
                expression = {'$concatArrays': [
                    ['$v']*64, {'$cond': [condition, ['$v']*64, ['$v']*64]},
                    ['x'*(padding+offset)],
                ]}
                if cached == 'before':
                    expression = {'$cond': [{'$eq': ['$v.s', '']}, expression, expression]}
                actual.append(traced(db, [{'$project': {'_id': 0, 'r': {'$isArray': expression}}}], batch=batch))
                if batch == 101:
                    assert any('error' in response for response in actual[-1]) == (offset > 0), (cached, offset, actual[-1])
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
