"""Expensive rechecks force the default 5 ms delete batch budget to expire."""
from aggregate_cases import compare
from delete_yield_cases import outcome, predicate


def delete_timed_drains(addresses, client):
    cases = [(total, failure) for total in [2, 3, 4] for failure in range(-1, total)]
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.delete_timed_drains
            connection.drop_database(db.name)
            actual = []
            for total, failure in cases:
                db.rows.delete_many({})
                db.rows.insert_many([{'_id': i, 'n': 500000 if i == failure else 390000}
                                     for i in range(total)])
                result = outcome(db, {'delete': 'rows', 'deletes': [{'q': predicate(), 'limit': 0}]})
                # Every predicate is slow enough to cross the default yield and
                # drain intervals. Successful reverse-order rechecks commit one
                # at a time, so a later failure preserves those earlier commits.
                assert result == {'n': total if failure == -1 else 0,
                                  'errors': [] if failure == -1 else [(0, 146)],
                                  'remaining': list(range(failure + 1))}, (total, failure, result)
                actual.append(result)
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)
