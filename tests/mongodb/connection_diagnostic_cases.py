"""Build and connection metadata, with explicit build-specific normalization."""
from itertools import product
from bson import BSON, Binary, Int64, Timestamp, Decimal128
from transaction_generic_cases import rawdoc
from raw_bson_string_cases import RawString
from transaction_command_raw_cases import wire_command

SID = {'id': Binary(bytes([235])*16, 4)}
VALUES = [None, False, True, 0, 1, Int64(1), 1.5, Decimal128('1.5'), 'x', [], {}, Binary(b'x'), Timestamp(1, 1)]


def requests(names=('buildInfo', 'buildinfo', 'connectionStatus')):
    for name, database in product(names, ['admin', 'test']):
        for index, value in enumerate(VALUES):
            yield [name, database, 'parameter', index], BSON.encode({name:value, '$db':database})
        for field, value in product(['showPrivileges','unknown','help','maxTimeMS','readConcern','writeConcern'], VALUES):
            yield [name, database, field, str(value)], BSON.encode({name:1, field:value, '$db':database})
        for fields in [{}, {'apiVersion':'1'}, {'apiVersion':'1','apiStrict':True}, {'apiVersion':'2'},
                       {'apiStrict':True}, {'lsid':SID}, {'lsid':SID,'txnNumber':Int64(1)},
                       {'autocommit':False}, {'help':True,'unknown':1},
                       {'help':True,'showPrivileges':'bad'}, {'showPrivileges':True,'unknown':1},
                       {'showPrivileges':True,'readConcern':{'level':'majority'}},
                       {'writeConcern':{'w':2}}, {'lsid':{}}, {'maxTimeMS':-1}]:
            yield [name, database, 'metadata', str(fields)], BSON.encode({name:1, **fields, '$db':database})
    bad = [('showPrivileges','bad'),('unknown',1),('help','bad'),('maxTimeMS',-1),
           ('readConcern',{'unknown':1}),('writeConcern',{'w':2}),('lsid',{}),
           ('txnNumber',Int64(1)),('apiVersion','2'),('$readPreference',{'mode':'bad'})]
    for name in names:
        for first, second in product(bad, bad):
            if first[0] == second[0]:continue
            for help_fields in [[], [('help',True)]]:
                yield [name,'precedence',first[0],second[0],bool(help_fields)], rawdoc([(name,1),first,second]+help_fields+[('$db','admin')]).raw
        for value in [None,1,{},'', 'a b','a.b','a\0b','x'*64,RawString(b'x\xff'),RawString(b'x\xff b')]:
            for fields in [[],[('help',True)],[('unknown',1)],[('lsid',{})],[('txnNumber',Int64(1))]]:
                yield [name,'database',str(value),str(fields)],rawdoc([(name,1),('$db',value)]+fields).raw
        yield [name,'missing database'],rawdoc([(name,1)]).raw
        for field, valid in [('showPrivileges',False),('help',False),('lsid',SID),('readConcern',{}),
                             ('writeConcern',{}),('apiVersion','1'),('comment',{}),(name,1)]:
            for first,second in [(valid,valid),(None,valid),(valid,None),('bad',valid),(valid,'bad')]:
                yield [name,'duplicate',field,str(first),str(second)],rawdoc([(name,1),(field,first),(field,second),('$db','admin')]).raw
        for field, value in product(['stmtId','clientOperationKey','$clusterTime'], VALUES):
            yield [name,'generic',field,str(value)],BSON.encode({name:1,field:value,'$db':'admin'})
        for level in ['local','majority','snapshot','available','linearizable']:
            for extra in [{},{'afterClusterTime':Timestamp(1,1)},{'afterOpTime':{'ts':Timestamp(1,1),'t':Int64(1)}}]:
                yield [name,'read concern',level,str(extra)],BSON.encode({name:1,'readConcern':{'level':level,**extra},'$db':'admin'})


BUILD_FIELDS = ['version','gitVersion','modules','allocator','javascriptEngine','sysInfo','versionArray',
                'openssl','buildEnvironment','bits','debug','maxBsonObjectSize','storageEngines','ok']


def normalize(encoded, reference):
    # Error strings may contain arbitrary BSON string bytes. Keep those replies
    # byte-for-byte; only successful buildInfo documents need text decoding.
    if not encoded[4:].startswith(b'\x02version\0'):
        return encoded.hex()
    reply = BSON(encoded).decode()
    assert list(reply) == BUILD_FIELDS, list(reply)
    for field in ['version','gitVersion','allocator','javascriptEngine','sysInfo']:
        assert isinstance(reply[field], str) and (reply[field] or field == 'sysInfo'), (field, reply[field])
    for field in ['modules','storageEngines']:
        assert isinstance(reply[field], list) and all(isinstance(value,str) for value in reply[field])
    assert isinstance(reply['versionArray'],list) and len(reply['versionArray']) == 4
    assert all(type(value) is int for value in reply['versionArray'])
    assert isinstance(reply['openssl'],dict) and isinstance(reply['buildEnvironment'],dict)
    assert type(reply['debug']) is bool
    assert type(reply['bits']) is int and reply['bits'] == 64
    assert type(reply['maxBsonObjectSize']) is int and reply['maxBsonObjectSize'] == 16*1024*1024
    if reference:
        assert reply['version'] == '8.0.38' and reply['versionArray'] == [8,0,38,0]
        assert 'wiredTiger' in reply['storageEngines']
    else:
        assert reply['version'].startswith('8.0.0-mako-') and reply['versionArray'] == [8,0,0,0]
        assert reply['storageEngines'] == ['sto-rocksdb']
        assert reply['javascriptEngine'] == 'QuickJS' and reply['allocator'] == 'system'
        assert reply['modules'] == [] and reply['openssl'] == {}
        assert reply['buildEnvironment']['rustc'].startswith('rustc ')
        assert reply['buildEnvironment']['tlsLibrary'] == 'rustls'
        assert reply['buildEnvironment']['makoVersion'] in reply['version']
        assert reply['buildEnvironment']['target_arch'] == 'x86_64'
        assert reply['buildEnvironment']['mongodbCompatibilityVersion'] == '8.0'
    # These fields report the actual implementation/build, not portable results.
    for field in BUILD_FIELDS:
        if field not in ['bits','maxBsonObjectSize','ok']:
            reply[field] = '<implementation-specific>'
    return BSON.encode(reply).hex()


def observe(rows, reference): pass


def validated_replies(rows, reference):
    # A one-millisecond read can time out on either endpoint under load.
    # Accept only an exact match to the corresponding no-deadline result
    # or the complete MaxTimeMSExpired response. Keep the raw observations.
    baseline = {tuple(r['case'][:2]): bytes.fromhex(r['reply']) for r in rows
                if r['case'][2:] == ['metadata', '{}']}
    expired = BSON.encode({'ok': 0.0, 'errmsg': 'operation exceeded time limit',
                           'code': 50, 'codeName': 'MaxTimeMSExpired'})
    for row in rows:
        case = row['case']
        reply = bytes.fromhex(row['reply'])
        if len(case) == 4 and case[1] in ('admin', 'test') and case[2] == 'maxTimeMS':
            deadline = BSON(bytes.fromhex(row['command'])).decode()['maxTimeMS']
            if type(deadline) in (int, Int64) and deadline == 1:
                ordinary = baseline[tuple(case[:2])]
                assert BSON(ordinary).decode()['ok'] == 1
                assert reply in (ordinary, expired), (case, reply.hex())
                reply = ordinary
        yield normalize(reply, reference)


def connection_diagnostics(addresses, client):
    cases = list(requests()); expected = None
    for address in reversed(addresses):
        rows = [{'case':label,'command':command.hex(),'reply':wire_command(address,command).hex()} for label,command in cases]
        observe(rows, expected is None)
        actual = list(validated_replies(rows, expected is None))
        if expected is not None:
            differences = [(i,cases[i][0],actual[i],expected[i]) for i in range(len(cases)) if actual[i]!=expected[i]]
            assert not differences,differences[:20]
        expected = actual
    return len(cases)
