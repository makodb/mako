"""Additional listDatabases envelope types and combined execution constraints."""
from bson import BSON, Decimal128, Int64, Timestamp
from aggregate_cases import compare
from bulk_write_cases import raw_command
from database_listing_cases import setup, state, summary, NAMES, SCOPE

def observe(rows, reference): pass

def database_listing_envelope(addresses, client):
    choices = {
        'readConcern': [[], 'x', False, {'level': None}, {'level': 1}, {'unknown': 1},
            {'afterClusterTime': None}, {'afterClusterTime': 1}, {'afterClusterTime': Timestamp(0, 0)},
            {'atClusterTime': None}, {'atClusterTime': 1}, {'atClusterTime': Timestamp(1, 1)},
            {'afterOpTime': None}, {'afterOpTime': 1}, {'afterOpTime': {}},
            {'afterOpTime': {'ts': Timestamp(1, 1), 't': Int64(1)}},
            {'provenance': None}, {'provenance': 'clientSupplied'}, {'provenance': 'customDefault'},
            {'provenance': 'implicitDefault'}, {'provenance': 'unknown'}, {'provenance': 1},
            {'comment': 1}, {'afterOpTime': {'comment': 1}}],
        '$readPreference': [{'mode': None}, {'mode': 1}, {'mode': 'unknown'}, {'mode': 'secondary'},
            {'mode': 'nearest'}, {'mode': 'primaryPreferred'}, {'mode': 'secondary', 'tags': []},
            {'mode': 'secondary', 'tags': [{}]}, {'mode': 'secondary', 'tags': [{'region': 'x'}]},
            {'mode': 'primary', 'tags': [{'region': 'x'}]}, {'mode': 'primary', 'unknown': 1},
            {'mode': 'secondary', 'maxStalenessSeconds': 90}, {'mode': 'secondary', 'maxStalenessSeconds': -1},
            {'mode': 'secondary', 'maxStalenessSeconds': 1}, {'mode': 'primary', 'hedge': {}},
            {'mode': 'nearest', 'hedge': {'enabled': False}},
            {'mode': 'primary', 'hedge': {'comment': 1}}, {'mode': 'primary', 'hedge': {'enabled': 1}}],
        'maxTimeMS': [float('nan'), float('inf'), -float('inf'), Decimal128('NaN'),
            # Keep successful parsing independent of catalog scan duration.
            # Dedicated runtime cases test expiration inside an expensive filter.
            Decimal128('Infinity'), Decimal128('60001.5'), -0.5, Int64(9223372036854775807)],
        'nameOnly': [float('nan'), float('inf'), Decimal128('NaN')],
        'comment': [None, 1, {'note': 'x'}, []],
    }
    pairs = [({'readConcern': {'level': 'majority'}}, 'test'), ({'writeConcern': {}}, 'test'),
        ({'maxTimeMS': -1}, 'test'), ({'help': True, 'readConcern': {'level': 1}}, 'admin'),
        ({'help': True, 'readConcern': []}, 'admin')]
    expected = None
    for address in reversed(addresses):
        actual, labels, captures = [], [], []
        with client(address) as connection:
            setup(connection); before = state(connection)
            commands = [([field, i], {field: value}, 'admin') for field, values in choices.items() for i, value in enumerate(values)]
            commands.extend((['pair', i], patch, db) for i, (patch, db) in enumerate(pairs))
            for label, patch, database in commands:
                command = {'listDatabases': 1, 'nameOnly': True, 'filter': SCOPE, **patch}
                reply = raw_command(address, database, command); value = summary(reply)
                captures.append({'case': label, 'database': database, 'command': BSON.encode(command).hex(), 'reply': reply.raw.hex(), 'summary': value})
                actual.append(value); labels.append(label)
            assert state(connection) == before
            for name in NAMES: connection.drop_database(name)
        observe(captures, expected is None); compare(actual, expected, labels); expected = actual
    return len(actual)
