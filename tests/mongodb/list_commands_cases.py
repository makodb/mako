"""Command discovery, exact descriptors and ordered request validation."""
import hashlib
from bson import BSON, Binary, Int64
from connection_diagnostic_cases import requests
from connection_diagnostic_wire_cases import requests as wire_requests
from transaction_command_raw_cases import wire_command
from transaction_generic_wire_cases import exchange
from parameter_cases import NAMES as PARAMETERS, RUNTIME
from replica_commands_cases import REPLICA
from sharding_commands_cases import SHARDING
import command_discovery

NAMES = sorted(REPLICA + SHARDING + ['abortTransaction', 'aggregate', 'buildInfo', 'bulkWrite', 'collMod', 'collStats',
    'commitTransaction', 'connectionStatus', 'count', 'create', 'createIndexes', 'currentOp',
    'dataSize', 'dbHash', 'dbStats', 'delete', 'distinct', 'drop', 'dropDatabase', 'dropIndexes',
    'endSessions', 'explain', 'filemd5', 'find', 'findAndModify', 'getCmdLineOpts', 'getMore', 'hello', 'insert', 'isMaster',
    'killAllSessions', 'killAllSessionsByPattern', 'killCursors', 'killOp', 'killSessions',
    'listCollections', 'listCommands', 'listDatabases', 'fsync', 'fsyncUnlock', 'lockInfo',
    'connPoolStats', 'connPoolSync', 'features', 'dropConnections', 'getLog', 'logRotate', 'rotateCertificates', 'shutdown',
    'serverStatus', 'top', 'hostInfo',
    'mapReduce',
    'applyOps',
    'authenticate', 'logout', 'saslStart', 'saslContinue',
    'createUser', 'dropAllUsersFromDatabase', 'dropUser', 'grantRolesToUser', 'revokeRolesFromUser', 'updateUser', 'usersInfo',
    'createRole', 'dropAllRolesFromDatabase', 'dropRole', 'grantPrivilegesToRole', 'grantRolesToRole', 'invalidateUserCache', 'revokePrivilegesFromRole', 'revokeRolesFromRole', 'rolesInfo', 'updateRole',
    'profile',
    'convertToCapped', 'cloneCollectionAsCapped',
    'setFeatureCompatibilityVersion', 'compactStructuredEncryptionData',
    'getClusterParameter', 'setClusterParameter',
    'listIndexes', 'ping', 'planCacheClear', 'planCacheClearFilters', 'planCacheListFilters',
    'planCacheSetFilter', 'reIndex', 'refreshSessions', 'renameCollection', 'autoCompact', 'compact',
    'splitVector', 'checkShardingIndex', 'autoSplitVector',
    'configureQueryAnalyzer', 'removeQuerySettings', 'setQuerySettings',
    'createSearchIndexes', 'dropSearchIndex', 'updateSearchIndex', 'listSearchIndexes', 'setIndexCommitQuorum',
    'getParameter', 'setParameter', 'startSession', 'update', 'validate', 'validateDBMetadata', 'whatsmyuri'])


def normalize(encoded, reference, test_commands=False):
    if not encoded[4:].startswith(b'\x03commands\0'):
        return encoded.hex()
    reply = BSON(encoded).decode()
    assert list(reply) == ['commands', 'ok'] and reply['ok'] == 1.0
    commands = reply['commands']
    names = sorted(NAMES + (['refreshLogicalSessionCacheNow'] if test_commands else []))
    if test_commands and reference:
        assert len(commands) == 323
    else:
        extra = ["refreshLogicalSessionCacheNow"] if test_commands else []
        listed = command_discovery.assert_names(commands, "direct", reference, extra)
        assert listed == NAMES
    # Help lists parameters available on each server. Validate this section
    # separately and compare the remaining descriptor fields byte for byte.
    for name in ("getParameter", "setParameter"):
        text = commands[name]["help"]
        assert text.startswith(name[:3] + " administrative option(s)\n")
        supported = [line.strip() for line in text.split("supported:\n", 1)[1].splitlines() if line.startswith("  ")]
        expected = PARAMETERS if name == "getParameter" else RUNTIME
        if reference:
            assert set(expected).issubset(supported)
        else:
            assert supported == expected, (name, supported, expected)
        commands[name]["help"] = "<validated parameter help>"
    reply['commands'] = {name: commands[name] for name in names}
    return BSON.encode(reply).hex()


def retain(encoded, replies):
    digest = hashlib.sha256(encoded).hexdigest()
    replies[digest] = encoded.hex()
    return digest


def observe(rows, reference): pass


def compare(actual, expected, cases):
    if expected is not None:
        differences = [case for case, got, wanted in zip(cases, actual, expected, strict=True) if got != wanted]
        assert not differences, (len(differences), differences[:20])


def list_commands_envelopes(addresses, client):
    cases = list(requests(('listCommands',))); expected = None
    for address in reversed(addresses):
        rows, replies, actual = [], {}, []
        catalog = None
        try:
            for case, command in cases:
                reply = wire_command(address, command)
                rows.append({'case': case, 'command': command.hex(), 'reply_sha256': retain(reply, replies)})
                normalized = normalize(reply, expected is None)
                if reply[4:].startswith(b'\x03commands\0'):
                    if catalog is None: catalog = normalized
                    assert normalized == catalog
                if len(case) > 3 and case[1] in ['admin', 'test'] and case[2] == 'maxTimeMS':
                    deadline = BSON(command).decode()['maxTimeMS']
                    if type(deadline) in (int, Int64) and deadline > 0:
                        # Scheduling can exhaust a 1 ms deadline on either
                        # endpoint. Validate both complete legal replies.
                        timeout = BSON.encode({'ok': 0.0, 'errmsg': 'operation exceeded time limit',
                            'code': 50, 'codeName': 'MaxTimeMSExpired'})
                        assert catalog is not None and (normalized == catalog or reply == timeout)
                        normalized = '<validated-positive-deadline-outcome>'
                actual.append(normalized)
        finally:
            observe({'cases': rows, 'replies': replies}, expected is None)
        compare(actual, expected, [case for case, _ in cases]); expected = actual
    return len(cases)


def list_commands_wire(addresses, client):
    cases = list(wire_requests(('listCommands',))); expected = None
    for address in reversed(addresses):
        rows, replies, actual = [], {}, []
        try:
            for case, frame in cases:
                result = exchange(address, frame)
                normalized = {'closed': result['closed'], 'replies': []}
                for reply in result['replies']:
                    encoded = bytes.fromhex(reply.pop('reply'))
                    normalized['replies'].append({**reply, 'reply': normalize(encoded, expected is None)})
                    reply['reply_sha256'] = retain(encoded, replies)
                rows.append({'case': case, 'frame': frame.hex(), 'result': result})
                actual.append(normalized)
        finally:
            observe({'cases': rows, 'replies': replies}, expected is None)
        compare(actual, expected, [case for case, _ in cases]); expected = actual
    return len(cases)


def list_commands_sessions(addresses, client):
    from bulk_write_cases import raw_command
    from session_metadata_cases import uid
    cases = [('admin', {}), ('sample', {}), ('admin', {'help': True}),
        ('admin', {'showPrivileges': True}), ('admin', {'showPrivileges': 'bad'}),
        ('admin', {'unknown': 1}), ('admin', {'apiVersion': '2'}),
        ('admin', {'txnNumber': Int64(1)}), ('admin', {'autocommit': False}),
        ('admin', {'readConcern': {'unknown': 1}}), ('admin', {'writeConcern': {'w': 2}}),
        ('admin', {'maxTimeMS': -1}), ('a.b', {}), ('a b', {})]
    expected = None
    for address in reversed(addresses):
        rows, replies, actual = [], {}, []
        try:
            for index, (database, fields) in enumerate(cases):
                sid = {'id': Binary(bytes([239, index])+bytes(14), 4)}
                assert raw_command(address, 'admin', {'endSessions': [sid]})['ok']
                command = BSON.encode({'listCommands': 1, 'lsid': sid, **fields, '$db': database})
                reply = wire_command(address, command)
                assert raw_command(address, 'admin', {'refreshLogicalSessionCacheNow': 1})['ok']
                stored = raw_command(address, 'config', {'find': 'system.sessions',
                    'filter': {'_id': {'id': sid['id'], 'uid': uid}}})
                assert stored['ok']
                rows.append({'case': index, 'command': command.hex(), 'reply_sha256': retain(reply, replies),
                    'stored': stored.raw.hex()})
                actual.append([normalize(reply, expected is None, test_commands=True), bool(stored['cursor']['firstBatch'])])
                assert raw_command(address, 'admin', {'endSessions': [sid]})['ok']
                assert raw_command(address, 'admin', {'refreshLogicalSessionCacheNow': 1})['ok']
        finally:
            observe({'cases': rows, 'replies': replies}, expected is None)
        compare(actual, expected, cases); expected = actual
    return len(cases)
