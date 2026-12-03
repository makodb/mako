"""Database discovery, filters, option parsing and catalog lifecycle."""
from bson import BSON, Decimal128, Int64, Regex, Timestamp
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command, canonical

PREFIX = 'database_listing_'
NAMES = [PREFIX + name for name in ['alpha', 'beta', 'λ', 'empty', 'gone']]
SCOPE = {'name': {'$regex': '^' + PREFIX}}


def observe(rows, reference):
    pass


def summary(reply):
    """Disk byte counts are engine measurements; check type, sign and totals.

    Preserve every other reply field, including per-database field order. Database
    ordering is unspecified by the API, so compare that array by name. No error
    fields or metadata are removed. Raw measurements remain in observe captures.
    """
    if not reply.get('ok') or 'databases' not in reply:
        return canonical(reply)
    result = {key: reply[key] for key in reply}
    rows = []
    total = 0
    for item in reply['databases']:
        row = {key: item[key] for key in item}
        assert isinstance(row['name'], str)
        if 'sizeOnDisk' in row:
            assert isinstance(row['sizeOnDisk'], Int64) and row['sizeOnDisk'] >= 0, row
            assert type(row['empty']) is bool, row
            total += row['sizeOnDisk']
            row['sizeOnDisk'] = Int64(0)
        rows.append(row)
    result['databases'] = sorted(rows, key=lambda row: row['name'])
    assert len({row['name'] for row in rows}) == len(rows)
    if 'totalSize' in result:
        assert isinstance(result['totalSize'], Int64) and result['totalSize'] == total, result
        assert isinstance(result['totalSizeMb'], Int64) and result['totalSizeMb'] == total // (1024 * 1024), result
        result['totalSize'] = result['totalSizeMb'] = Int64(0)
    else:
        assert all(list(row) == ['name'] for row in rows), rows
        assert 'totalSizeMb' not in result
    return canonical(result)


def setup(connection):
    for name in NAMES: connection.drop_database(name)
    connection[NAMES[0]].create_collection('rows')
    connection[NAMES[1]].rows.insert_many([{'_id': 1, 'n': 2}, {'_id': 2, 'n': 3}])
    connection[NAMES[1]].rows.create_index('n', name='n_1')
    connection[NAMES[2]].rows.insert_one({'_id': 3, 'label': 'λ'})
    connection[NAMES[3]].rows.insert_one({'_id': 4}); connection[NAMES[3]].rows.drop()
    connection[NAMES[4]].rows.insert_one({'_id': 5}); connection.drop_database(NAMES[4])


def state(connection):
    codec = CodecOptions(document_class=RawBSONDocument)
    result = {}
    for name in NAMES:
        db = connection[name]
        result[name] = {collection: {'rows': [r.raw.hex() for r in db[collection].with_options(codec_options=codec).find().sort('_id', 1)],
                                    'indexes': [BSON.encode(dict(spec)).hex() for spec in db[collection].list_indexes()]}
                        for collection in sorted(db.list_collection_names())}
    return result


def requests():
    base = {'listDatabases': 1, 'nameOnly': True, 'filter': SCOPE}
    for value in [1, 0, None, False, 'x', [], {}]:
        for names in [True, False]:
            yield ['command_value', value, names], {**base, 'listDatabases': value, 'nameOnly': names}, 'admin'
    options = {
        'nameOnly': [None, False, True, 0, 1, -1, 1.5, Decimal128('0.5'), 'x', [], {}],
        'authorizedDatabases': [None, False, True, 0, 1, Int64(1), 1.0, 'x', [], {}],
        'filter': [None, {}, [], 1, False, 'x', {'name': NAMES[1]}, {'name': {'$in': [NAMES[0], NAMES[2]]}},
                   {'name': Regex('β|λ')}, {'name': {'$not': {'$eq': NAMES[1]}}},
                   {'empty': True}, {'empty': False}, {'empty': {'$exists': True}},
                   {'sizeOnDisk': {'$exists': True}}, {'sizeOnDisk': {'$type': 'long'}},
                   {'sizeOnDisk': {'$gte': 0}}, {'sizeOnDisk': {'$lt': 0}},
                   {'$expr': {'$eq': ['$name', NAMES[1]]}}, {'$where': 'return true'},
                   {'$text': {'$search': 'x'}}, {'$unknown': 1}, {'name': {'$unknown': 1}},
                   {'$and': []}, {'name': {'$regex': '['}}, {'$expr': {'$divide': [1, 0]}}],
        'writeConcern': [None, 1, {}, {'w': 1}, {'w': 2}],
        'readConcern': [None, 1, {}, {'level': 'local'}, {'level': 'majority'}, {'level': 'available'},
                        {'level': 'linearizable'}, {'level': 'snapshot'}, {'level': 'unknown'}, {'afterClusterTime': Timestamp(1, 1)}],
        'maxTimeMS': [None, False, 0, -1, 1.5, Int64(2147483648), 'x', {}, 5000],
        'help': [True, 1, 'x', False, None],
        '$readPreference': [None, 1, {}, {'mode': 'primary'}, {'mode': 'secondaryPreferred'}],
        'unknown': [1], 'collation': [{}], 'let': [{}], 'cursor': [{}],
    }
    for field, values in options.items():
        for i, value in enumerate(values):
            for names in [True, False]:
                command = {**base, 'nameOnly': names, field: value}
                if field == 'filter' and isinstance(value, dict): command['filter'] = {'$and': [SCOPE, value]}
                yield [field, i, names], command, 'admin'
    for extra in [{'apiVersion': '1'}, {'apiVersion': '1', 'apiStrict': True}, {'apiVersion': '1', 'apiDeprecationErrors': True}]:
        yield ['api', extra], {**base, **extra}, 'admin'
    for name in ['test', NAMES[0]]:
        yield ['database', name], base, name


def database_listing(addresses, client):
    expected = None
    for address in reversed(addresses):
        actual, labels, captures = [], [], []
        with client(address) as connection:
            setup(connection)
            before = state(connection)
            for label, command, database in requests():
                reply = raw_command(address, database, command)
                # Explicit null filters have the default empty predicate, so the
                # returned list can contain the reference server's own databases.
                if label[0] == 'filter' and label[1] == 0 and reply.get('ok'):
                    summary(reply)  # Validate the original totals before scoping.
                    values = {key: reply[key] for key in reply}
                    values['databases'] = [row for row in reply['databases'] if row['name'].startswith(PREFIX)]
                    if 'totalSize' in values:
                        values['totalSize'] = Int64(sum(row['sizeOnDisk'] for row in values['databases']))
                        values['totalSizeMb'] = Int64(values['totalSize'] // (1024 * 1024))
                    observed = summary(values)
                else: observed = summary(reply)
                captures.append({'case': label, 'database': database, 'command': BSON.encode(command).hex(), 'reply': reply.raw.hex(), 'summary': observed})
                actual.append(observed); labels.append(label)
            after = state(connection); assert after == before
            captures.append({'case': ['catalog_unchanged'], 'state': after});actual.append(after);labels.append(['catalog_unchanged'])
            for name in NAMES: connection.drop_database(name)
        observe(captures, expected is None); compare(actual, expected, labels); expected = actual
    return len(actual)
