"""Keep serving after deep computed arrays, including a pinned reference crash."""
from itertools import product

from bson import BSON
from group_n_cases import traced


def expression_intermediate_cleanup_cases(address, client):
    # MongoDB 8.0.38 segfaults freeing the 198-stage $bsonSize case. Run these
    # survival assertions only on Mako; do not count a reference crash as a pass.
    expressions = [({'$bsonSize': '$v'}, 31393, 'Location31393'),
                   ({'$binarySize': '$v'}, 51276, 'Location51276'),
                   ({'$tsSecond': '$v'}, 5687301, 'Location5687301'),
                   ({'$tsIncrement': '$v'}, 5687302, 'Location5687302'),
                   ({'$bsonSize': {'value': '$v'}}, 15, 'Overflow'),
                   ({'$literal': 1}, None, None)]
    cases = list(product([30, 198], expressions, [0, 101]))
    with client(address) as connection:
        db = connection.expression_intermediate_cleanup
        connection.drop_database(db.name)
        value = 1
        for _ in range(170):
            value = [value]
        db.rows.insert_one({'_id': 0, 'v': value})
        for depth, (expression, code, name), batch in cases:
            # Nested assignment traverses the existing arrays. Each stage
            # adds about 170 levels, rather than wrapping the value just once.
            pipeline = [{'$set': {'v': {'a': '$v'}}} for _ in range(depth)]
            pipeline += [{'$project': {'_id': 0, 'r': expression}}]
            result = traced(db, pipeline, batch=batch)
            phase = 'getMore' if batch == 0 else 'aggregate'
            expected = [('aggregate', True, [])] if batch == 0 else []
            if code is None:
                expected.append((phase, batch == 0, [BSON.encode({'r': 1}).hex()]))
                if batch == 0:
                    expected.append(('getMore', False, []))
            else:
                expected.append((phase, 'error', code, name))
            assert result == expected, (depth, expression, batch, result, expected)
            assert db.command('ping')['ok'] == 1
            assert db.rows.count_documents({}) == 1
        connection.drop_database(db.name)
    return len(cases)
