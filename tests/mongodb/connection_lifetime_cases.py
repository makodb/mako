"""A clean socket remains usable before and after an idle minute."""
from contextlib import ExitStack
import time

from cursor_resource_cases import wire_database
from aggregate_cases import compare


def connection_idle_cases(addresses, client):
    observations = []
    with ExitStack() as stack:
        peers = []
        for address in addresses:
            connection = stack.enter_context(client(address))
            db = connection.connection_idle
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i} for i in range(3)])
            fresh, established, cursor_peer = [stack.enter_context(wire_database(address, db.name)) for _ in range(3)]
            assert established.command({'ping': 1})['ok'] == 1
            cursor = cursor_peer.command({'find': 'rows', 'sort': {'_id': 1}, 'batchSize': 1})['cursor']
            assert cursor['id'] and cursor['firstBatch'] == [{'_id': 0}]
            peers.append((connection, fresh, established, cursor_peer, cursor['id']))
        # Cross the development server's former default 60-second socket limit.
        time.sleep(65)
        for connection, fresh, established, cursor_peer, cursor_id in peers:
            hello = fresh.command({'hello': 1})
            ping = established.command({'ping': 1})
            cursor = cursor_peer.command({'getMore': cursor_id, 'collection': 'rows', 'batchSize': 10})['cursor']
            actual = [hello['ok'], hello['isWritablePrimary'], ping['ok'],
                      bool(cursor['id']), cursor['nextBatch']]
            assert actual == [1, True, 1, False, [{'_id': 1}, {'_id': 2}]], actual
            observations.append(actual)
            connection.drop_database('connection_idle')
    for actual in observations[1:]:
        compare(actual, observations[0], ['hello', 'writable', 'ping', 'cursor state', 'cursor rows'])
    return 3
