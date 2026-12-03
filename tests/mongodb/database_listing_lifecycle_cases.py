"""Database visibility through DDL and filters over engine-specific sizes."""
from bson import BSON
from aggregate_cases import compare
from bulk_write_cases import raw_command
from database_listing_cases import summary


def observe(rows, reference):
    pass


def database_listing_lifecycle(addresses, client):
    expected = None
    names = ['database_listing_lifecycle_a', 'database_listing_lifecycle_b']
    scope = {'name': {'$in': names}}
    for address in reversed(addresses):
        actual, labels, captures = [], [], []
        with client(address) as connection:
            for name in names: connection.drop_database(name)
            first, second = [connection[name] for name in names]

            def check(label, wanted):
                for name_only in [True, False]:
                    command = {'listDatabases': 1, 'filter': scope, 'nameOnly': name_only}
                    reply = raw_command(address, 'admin', command)
                    value = summary(reply)
                    assert reply.get('ok') == 1, dict(reply)
                    assert sorted(row['name'] for row in reply['databases']) == sorted(wanted)
                    captures.append({'case': [label, name_only], 'command': BSON.encode(command).hex(), 'reply': reply.raw.hex(), 'summary': value})
                    actual.append(value); labels.append([label, name_only])

            check('absent', [])
            first.create_collection('rows'); check('empty_collection', [names[0]])
            second.create_collection('rows'); check('two_databases', names)
            first.rows.insert_many([{'_id': n, 'n': n} for n in range(16)]); check('insert', names)
            first.rows.create_index('n'); check('index', names)
            second.rows.drop(); check('last_collection_drop', [names[0]])
            connection.admin.command({'renameCollection': names[0] + '.rows', 'to': names[1] + '.moved'})
            check('cross_database_rename', [names[1]])
            first.rows.insert_one({'_id': 1}); check('recreate_source', names)
            connection.drop_database(names[0]); check('drop_database', [names[1]])
            first.create_collection('new'); check('new_generation', names)
            second.moved.delete_many({}); check('empty_records', names)

            # Compare each engine's numeric predicates with its own measured
            # metadata. The physical byte counts themselves need not coincide.
            baseline = raw_command(address, 'admin', {'listDatabases': 1, 'filter': scope})
            summary(baseline)
            captures.append({'case': ['metric_baseline'], 'reply': baseline.raw.hex()})
            sizes = {row['name']: row['sizeOnDisk'] for row in baseline['databases']}
            tests = {'$eq': lambda a, b: a == b, '$ne': lambda a, b: a != b,
                     '$lt': lambda a, b: a < b, '$lte': lambda a, b: a <= b,
                     '$gt': lambda a, b: a > b, '$gte': lambda a, b: a >= b}
            for operator, predicate in tests.items():
                for index, threshold in enumerate([-1, 0, min(sizes.values()), max(sizes.values()), max(sizes.values()) + 1]):
                    command = {'listDatabases': 1, 'filter': {'$and': [scope, {'sizeOnDisk': {operator: threshold}}]}}
                    reply = raw_command(address, 'admin', command); summary(reply)
                    wanted = sorted(name for name, size in sizes.items() if predicate(size, threshold))
                    found = sorted(row['name'] for row in reply['databases'])
                    assert found == wanted, (operator, threshold, sizes, dict(reply))
                    label = ['numeric_filter', operator, index]
                    captures.append({'case': label, 'command': BSON.encode(command).hex(), 'reply': reply.raw.hex(), 'expected_names': wanted})
                    actual.append(True); labels.append(label)

            assert sorted(name for name in connection.list_database_names() if name in names) == names
            actual.append(True); labels.append(['pymongo_database_names'])
            assert sorted(row['name'] for row in connection.list_databases(filter=scope)) == names
            actual.append(True); labels.append(['pymongo_database_cursor'])
            second.moved.drop(); check('drop_renamed', [names[0]])
            connection.drop_database(names[0]); check('all_dropped', [])
        observe(captures, expected is None); compare(actual, expected, labels); expected = actual
    return len(actual)
