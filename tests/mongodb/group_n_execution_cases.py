"""Newer N-accumulator evaluation guards and deferred state errors."""
from itertools import product
from aggregate_cases import compare
from group_n_cases import traced
from group_ranked_cases import ranked


def group_n_runtime_order(addresses, client):
    operators = ['$firstN', '$lastN', '$minN', '$maxN', '$topN', '$bottomN']
    failing = {'$switch': {'branches': [{'case': {'$eq': ['$_id', 1]}, 'then': 1}]}}
    initializers = [1, '$missing', {'$isNumber': '$missing'},
                    {'$cond': [{'$eq': ['$missing', '$missing']}, False, 1]}]
    cases = [(0, op, n, output, classic, parallel, batch)
             for op, n, output, classic, parallel, batch in
             product(operators, initializers, ['$v', '$missing', failing, {'$size': '$v'}],
                     [False, True], [False, True], [0, 101])
             if op in ['$topN', '$bottomN'] or not parallel]
    later_failure = {'$switch': {'branches': [{'case': {'$eq': ['$_id', 0]}, 'then': 7}]}}
    missing_first = {'$cond': [{'$eq': ['$_id', 0]}, '$missing', later_failure]}
    cases += [(1, op, n, output, classic, False, batch)
              for op, n, output, classic, batch in
              product(operators, [1, 2, {'$isNumber': '$missing'}],
                      [later_failure, missing_first], [False, True], [0, 101])]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_n_runtime_order
            connection.drop_database(db.name)
            db.first_error.insert_one({'_id': 0, 'v': 1, 'a': [1], 'b': [2]})
            db.later_error.insert_many([{'_id': 0}, {'_id': 1}])
            results = []
            for source, op, n, output, classic, parallel, batch in cases:
                accumulator = (ranked(op, n, output, {'a': 1, 'b': 1} if parallel else {'_id': 1})
                               if op in ['$topN', '$bottomN'] else {op: {'n': n, 'input': output}})
                pipeline = [{'$sort': {'_id': 1}}] + ([{'$set': {'unused': 1}}] if classic else []) + [
                    {'$group': {'_id': None, 'n': accumulator}}]
                results.append(traced(db, pipeline, 'first_error' if source == 0 else 'later_error', batch))
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)
