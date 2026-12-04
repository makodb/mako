"""Lookup replies retain BSON types, outer order and cursor transitions."""
from bson import BSON
from bulk_write_cases import raw_command


def observe(rows, reference): pass


def normalized_document(document, unordered_paths):
    for path in unordered_paths:
        parent = document
        parts = path.split('.')
        for part in parts[:-1]:
            parent = parent.get(part) if isinstance(parent, dict) else None
        if isinstance(parent, dict) and isinstance(parent.get(parts[-1]), list):
            # The 432-case reference capture has 67 foreign-order differences
            # across indexes and basic versus empty-pipeline join plans. Compare
            # complete BSON multisets only for explicitly unsorted join arrays.
            parent[parts[-1]].sort(key=BSON.encode)
    return BSON.encode(document).hex()


def trace(address, database, command, batch_size, unordered_paths):
    replies = []; result = []; current = command
    for _ in range(256):
        reply = raw_command(address, database, current)
        replies.append(reply.raw.hex()); decoded = BSON(reply.raw).decode()
        if not decoded['ok']:
            result.append(['error', reply.raw.hex()]); break
        cursor = decoded['cursor']
        batch = cursor.get('firstBatch', cursor.get('nextBatch'))
        result.append([bool(cursor['id']), cursor['ns'],
                       [normalized_document(row, unordered_paths) for row in batch]])
        if not cursor['id']: break
        current = {'getMore': cursor['id'], 'collection': command['aggregate'], 'batchSize': batch_size}
    else: raise AssertionError(('cursor did not exhaust', command))
    return replies, result


def check(addresses, client, requests, setup, database, batch_size, unordered_paths):
    cases = list(requests()); expected = None
    for address in reversed(addresses):
        rows = []
        with client(address) as connection:
            connection.drop_database(database); db = connection[database]; setup(db)
            before = {name: [BSON.encode(row).hex() for row in db[name].find()]
                      for name in db.list_collection_names()}
            try:
                for case, command in cases:
                    replies, result = trace(address, database, command, batch_size, unordered_paths(case))
                    rows.append({'case': case, 'command': BSON.encode(command).hex(),
                                 'replies': replies, 'trace': result})
            finally: observe(rows, expected is None)
            actual = [row['trace'] for row in rows]
            after = {name: [BSON.encode(row).hex() for row in db[name].find()]
                     for name in db.list_collection_names()}
            assert before == after
            if expected is not None:
                differences = [row['case'] for row, wanted in zip(rows, expected, strict=True)
                               if row['trace'] != wanted]
                assert not differences, (len(differences), differences[:20])
            expected = actual
            connection.drop_database(database)
    return len(cases)


def lookup_envelopes(addresses, client):
    from lookup_envelope_cases import requests, setup
    return check(addresses, client, requests, setup, 'lookup_envelopes', 1, lambda case: [])


def lookup_equality(addresses, client):
    from lookup_equality_cases import requests, setup
    return check(addresses, client, requests, setup, 'lookup_equality', 7, lambda case: [case[3]])


def lookup_pipelines(addresses, client):
    from lookup_pipeline_cases import requests, setup
    return check(addresses, client, requests, setup, 'lookup_pipelines', 1, lambda case: [])


def lookup_intermediates(addresses, client):
    from lookup_intermediate_cases import requests, setup
    return check(addresses, client, requests, setup, 'lookup_intermediates', 1, lambda case: [])
