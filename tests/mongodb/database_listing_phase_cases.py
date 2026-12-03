"""Database listing option precedence and help dispatch."""
from bson import BSON
from aggregate_cases import compare
from bulk_write_cases import raw_command
from database_listing_cases import setup, state, summary, NAMES, SCOPE


def observe(rows, reference):
    pass


def database_listing_phases(addresses, client):
    pairs = [
        [('nameOnly', 'x'), ('authorizedDatabases', 1)],
        [('nameOnly', 'x'), ('filter', [])],
        [('nameOnly', 'x'), ('unknown', 1)],
        [('nameOnly', 'x'), ('readConcern', [])],
        [('nameOnly', 'x'), ('writeConcern', {})],
        [('nameOnly', 'x'), ('maxTimeMS', -1)],
        [('nameOnly', 'x'), ('$readPreference', None)],
        [('filter', {'$unknown': 1}), ('writeConcern', {})],
        [('filter', {'$unknown': 1}), ('readConcern', {'level': 'majority'})],
        [('filter', {'$unknown': 1}), ('$db', 'test')],
        [('filter', {'$unknown': 1}), ('nameOnly', 'x')],
        [('filter', {'$unknown': 1}), ('maxTimeMS', -1)],
        [('filter', {'$unknown': 1}), ('unknown', 1)],
        [('help', True), ('nameOnly', 'x')],
        [('help', True), ('$db', 'test')],
        [('help', True), ('writeConcern', {})],
        [('help', True), ('maxTimeMS', -1)],
        [('help', True), ('$readPreference', None)],
        [('readConcern', {'level': 1}), ('unknown', 1)],
        [('readConcern', {'level': 1}), ('writeConcern', {})],
        [('readConcern', {'level': 1}), ('maxTimeMS', -1)],
        [('$readPreference', None), ('unknown', 1)],
        [('$readPreference', None), ('writeConcern', {})],
        [('$readPreference', None), ('nameOnly', 'x')],
    ]
    expected = None
    for address in reversed(addresses):
        actual, labels, captures = [], [], []
        with client(address) as connection:
            setup(connection); before = state(connection)
            for i, pair in enumerate(pairs):
                for reverse in [False, True]:
                    patch = dict(reversed(pair) if reverse else pair)
                    base = {'listDatabases': 1, 'nameOnly': True, 'filter': SCOPE}
                    command = {**{k: v for k, v in base.items() if k not in patch}, **patch}
                    database = command.pop('$db', 'admin')
                    reply = raw_command(address, database, command); value = summary(reply)
                    label = [i, reverse]
                    captures.append({'case': label, 'database': database, 'command': BSON.encode(command).hex(), 'reply': reply.raw.hex(), 'summary': value})
                    actual.append(value); labels.append(label)
            after = state(connection); assert before == after
            for name in NAMES: connection.drop_database(name)
        observe(captures, expected is None); compare(actual, expected, labels); expected = actual
    return len(actual)
