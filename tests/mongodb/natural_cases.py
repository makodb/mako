"""New standalone collections preserve insertion order through natural scans."""
from bson import BSON, Binary, Decimal128, Int64
from pymongo.errors import OperationFailure
from sort_cases import drain


def natural_cases(addresses, client):
    rows = [{'_id': index * 17 % 37, 'v': index, 'group': index % 3} for index in range(20)]
    values = [1, -1, 0, 1.0, -1.0, 1.1, -1.1, Decimal128('1'), Decimal128('-1'),
              Decimal128('1.1'), Decimal128('1.5'), True, None, '1', {}, [],
              float('nan'), float('inf'), Int64(2**32+1), Int64(-(2**32)-1)]
    parser_cases = []
    for field in ['sort', 'hint']:
        for name in ['rows', 'missing']:
            for value in values:
                parser_cases.append({'find': name, field: {'$natural': value}})
            for spec in [{'$natural': 1, 'v': 1}, {'v': 1, '$natural': 1}, {}, None, [], 1, True]:
                parser_cases.append({'find': name, field: spec})
    for direction in [1, -1]:
        for hint in [{'$natural': direction}, {'$natural': -direction}, {'$natural': direction, 'v': 1},
                     {'_id': 1}, '_id_', {}, None]:
            parser_cases.append({'find': 'rows', 'sort': {'$natural': direction}, 'hint': hint})
    for value in [Int64(2**32+1), Int64(-(2**32)-1), Int64(2**32-1), float(2**32+1),
                  Decimal128(str(2**32+1)), float('inf'), Decimal128('Infinity')]:
        parser_cases.append({'find': 'rows', 'sort': {'v': value}})
    expected_parser = None
    count = 0
    for address in reversed(addresses):
        count = 0
        with client(address) as connection:
            database = connection.natural_compatibility
            database.rows.insert_many(rows)
            baseline = list(database.rows.find({}))
            assert baseline == rows
            actual_parser = []
            for index, command in enumerate(parser_cases):
                try:
                    outcome = ('ok', sorted(BSON.encode(row) for row in drain(database, command)))
                except OperationFailure as error:
                    outcome = ('error', error.code)
                if expected_parser is not None:
                    assert outcome == expected_parser[index], (command, outcome, expected_parser[index])
                actual_parser.append(outcome)
                count += 1
            expected_parser = actual_parser
            for direction in [1, -1]:
                natural = {'$natural': direction}
                ordered = baseline if direction == 1 else baseline[::-1]
                modes = [{'sort': natural}, {'hint': natural}, {'sort': {}, 'hint': natural},
                         {'sort': natural, 'hint': {}}, {'sort': natural, 'hint': natural}]
                for mode in modes:
                    for query in [{}, {'group': 2}, {'_id': baseline[3]['_id']}]:
                        matching = [row for row in ordered if all(row.get(k) == v for k, v in query.items())]
                        for skip in [0, 2, 100]:
                            for limit in [0, 3]:
                                for batch in [0, 2]:
                                    wanted = matching[skip:]
                                    if limit:
                                        wanted = wanted[:limit]
                                    command = {'find': 'rows', **mode, 'filter': query, 'skip': skip, 'limit': limit,
                                               'projection': {'_id': 1}, 'batchSize': batch, 'allowDiskUse': False}
                                    got = drain(database, command)
                                    assert got == [{'_id': row['_id']} for row in wanted], (command, got, wanted)
                                    count += 1
                # A natural hint forces a scan but the explicit field sort still
                # determines final order. The same hint disables the _id shortcut.
                got = drain(database, {'find': 'rows', 'sort': {'v': -1}, 'hint': natural,
                                       'filter': {'group': 1}, 'skip': 1, 'limit': 3, 'batchSize': 0})
                wanted = sorted((row for row in rows if row['group'] == 1), key=lambda row: -row['v'])[1:4]
                assert got == wanted
                count += 1
                cursor = database.command({'find': 'rows', 'sort': natural, 'batchSize': 1, 'singleBatch': True})['cursor']
                assert cursor['id'] == 0 and cursor['firstBatch'] == ordered[:1]
                count += 1
                assert drain(database, {'find': 'missing', 'sort': natural, 'hint': natural, 'batchSize': 0}) == []
                count += 1
            database.parallel.insert_one({'_id': 1, 'a': [1, 2], 'b': [3, 4]})
            for direction in [1, -1]:
                try:
                    drain(database, {'find': 'parallel', 'filter': {'_id': 1}, 'sort': {'a': 1, 'b': 1},
                                     'hint': {'$natural': direction}})
                    raise AssertionError('hinted query used the _id shortcut')
                except OperationFailure as error:
                    assert error.code == 2
                count += 1
            # Continuations include both the maximum inline key and hashed keys.
            large_ids = ['a' * (1024 * 1024 - 25), 'b' * (1024 * 1024 - 24),
                         Binary(b'x' * (2 * 1024 * 1024)), 1]
            database.keys.insert_many([{'_id': key, 'marker': index} for index, key in enumerate(large_ids)])
            database.neighbor.insert_one({'_id': 0, 'marker': 'wrong collection'})
            key_order = list(database.keys.find({}, {'marker': 1, '_id': 0}))
            for direction in [1, -1]:
                got = drain(database, {'find': 'keys', 'sort': {'$natural': direction}, 'batchSize': 1,
                                       'projection': {'marker': 1, '_id': 0}})
                assert got == (key_order if direction == 1 else key_order[::-1])
                count += 1
            # More than 32 MiB of input with small projected rows must stream
            # through one batch; unprojected rows obey the 16 MiB byte budget.
            for index in range(4):
                database.large.insert_one({'_id': index, 'payload': 'x' * (9 * 1024 * 1024)})
            for direction in [1, -1]:
                expected_ids = list(range(4)) if direction == 1 else list(reversed(range(4)))
                cursor = database.command({'find': 'large', 'sort': {'$natural': direction}, 'batchSize': 10,
                                           'allowDiskUse': False, 'projection': {'_id': 1}})['cursor']
                assert cursor['id'] == 0 and [row['_id'] for row in cursor['firstBatch']] == expected_ids
                cursor = database.command({'find': 'large', 'sort': {'$natural': direction}, 'batchSize': 10,
                                           'allowDiskUse': False})['cursor']
                actual_ids = [row['_id'] for row in cursor['firstBatch']]
                assert len(actual_ids) == 1
                while cursor['id']:
                    cursor = database.command({'getMore': cursor['id'], 'collection': 'large', 'batchSize': 10})['cursor']
                    assert len(cursor['nextBatch']) <= 1
                    actual_ids.extend(row['_id'] for row in cursor['nextBatch'])
                assert actual_ids == expected_ids
                count += 2
            database.large.drop()
            database.stage.insert_many([{'_id': 1, 'a': 'bad'}, {'_id': 2, 'a': [1, 2]}, {'_id': 3, 'a': 'bad'}])
            for direction in [1, -1]:
                result = drain(database, {'find': 'stage', 'sort': {'$natural': direction}, 'skip': 1, 'limit': 1,
                                          'projection': {'value': {'$slice': ['$a', 1]}}})
                assert result == [{'_id': 2, 'value': [1]}]
                count += 1
                cursor = database.command({'find': 'stage', 'sort': {'$natural': direction}, 'batchSize': 0,
                                           'projection': {'value': {'$slice': ['$a', 1]}}})['cursor']
                for code in [28724, 43]:
                    try:
                        database.command({'getMore': cursor['id'], 'collection': 'stage'})
                        raise AssertionError('projection error did not kill cursor')
                    except OperationFailure as error:
                        assert error.code == code
                    count += 1
                name = f'drop{direction}'
                database[name].insert_many([{'_id': index} for index in range(3)])
                cursor = database.command({'find': name, 'sort': {'$natural': direction}, 'batchSize': 1})['cursor']
                database[name].drop()
                for code in [175, 43]:
                    try:
                        database.command({'getMore': cursor['id'], 'collection': name})
                        raise AssertionError('drop did not kill cursor')
                    except OperationFailure as error:
                        assert error.code == code
                    count += 1
    return count
