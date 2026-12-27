"""Explain envelopes and measured single-plan find execution."""
from itertools import product
from bson import BSON, Binary, Decimal128, Int64, Regex, Timestamp
from transaction_generic_cases import rawdoc
from connection_diagnostic_cases import SID, VALUES


def envelope_requests():
    for field, value in product(['explain', 'verbosity', 'unknown', 'help', 'maxTimeMS',
                                  'readConcern', 'writeConcern'], VALUES):
        # These cases compare parsing and dispatch, so valid budgets must leave
        # time for either server under load. Expiration is a separate behavior.
        if field=='maxTimeMS':
            if type(value) is int and value>0:value=60001
            elif isinstance(value,Int64) and value>0:value=Int64(60001)
            elif isinstance(value,float) and value>0:value=60001.5
            elif isinstance(value,Decimal128):value=Decimal128('60001.5')
        command={'explain':{'ping':1},field:value,'$db':'explain_checks'}
        yield ['type', field, repr(value)],BSON.encode(command)
    bad = [('explain',False),('verbosity','bad'),('unknown',1),('help','bad'),
           ('maxTimeMS',-1),('readConcern',{'unknown':1}),('writeConcern',{}),
           ('lsid',{}),('txnNumber',Int64(1)),('apiVersion','2'),
           ('$readPreference',{'mode':'bad'})]
    for first, second in product(bad,bad):
        if first[0] == second[0]: continue
        for help_fields in [[], [('help',True)]]:
            pairs = [('explain',{'ping':1})] if first[0] != 'explain' and second[0] != 'explain' else []
            yield ['precedence',first[0],second[0],bool(help_fields)],rawdoc(pairs+[first,second]+help_fields+[('$db','explain_checks')]).raw
    for field, valid in [('explain',{'ping':1}),('verbosity','queryPlanner'),('help',False),
                         ('lsid',SID),('readConcern',{}),('writeConcern',{}),('apiVersion','1'),('comment',{})]:
        for first, second in [(valid,valid),(None,valid),(valid,None),('bad',valid),(valid,'bad')]:
            pairs=[] if field=='explain' else [('explain',{'ping':1})]
            yield ['duplicate',field,repr(first),repr(second)],rawdoc(pairs+[(field,first),(field,second),('$db','explain_checks')]).raw
    for nested in [{},{'ping':1},{'missingCommand':1},{'find':'missing','$db':'other'},
                   {'find':'missing','$db':1},{'find':'missing','$db':None}]:
        for help_fields in [{},{'help':True}]:
            yield ['nested',repr(nested),repr(help_fields)],BSON.encode({'explain':nested,**help_fields,'$db':'explain_checks'})
    for fields in [{}, {'apiVersion':'1'}, {'apiVersion':'1','apiStrict':True}, {'apiVersion':'2'},
                   {'apiStrict':True}, {'lsid':SID}, {'lsid':SID,'txnNumber':Int64(1)},
                   {'lsid':SID,'txnNumber':Int64(1),'autocommit':False,'startTransaction':True},
                   {'autocommit':False}, {'lsid':{}}, {'maxTimeMS':-1}]:
        yield ['metadata',repr(fields)],BSON.encode({'explain':{'ping':1},**fields,'$db':'explain_checks'})
    for level in ['local','majority','snapshot','available','linearizable']:
        for extra in [{},{'afterClusterTime':Timestamp(1,1)},{'afterOpTime':{'ts':Timestamp(1,1),'t':Int64(1)}}]:
            yield ['read concern',level,repr(extra)],BSON.encode({'explain':{'ping':1},'readConcern':{'level':level,**extra},'$db':'explain_checks'})


def find_requests():
    predicates=[{}, {'a':1}, {'a':{'$gte':1,'$lt':3}}, {'a':None}, {'a':{'$ne':1}},
        {'a':{'$in':[2,0,2]}}, {'a':{'$in':[]}}, {'a':{'$nin':[1,2]}},
        {'a':{'$exists':True}}, {'a':{'$exists':False}}, {'a':{'$type':'number'}},
        {'a':{'$mod':[2,1]}}, {'a':{'$bitsAnySet':[1,0]}}, {'items':{'$size':2}},
        {'text':Regex('a','i')}, {'items':{'$elemMatch':{'$gte':1,'$lt':3}}},
        {'obj':{'$elemMatch':{'x':1}}}, {'$or':[{'a':1},{'a':2}]},
        {'$nor':[{'a':1}]}, {'$expr':{'$gt':['$a',1]}},
        {'$expr':{'$divide':['$a',0]}}, {'$expr':{'$divide':[1,0]}}]
    for collection, level, (index, predicate), options in product(
            ['missing','empty','rows'], [None,'queryPlanner','executionStats','allPlansExecution'],
            enumerate(predicates), [{},{'skip':2,'limit':3},{'projection':{'_id':0,'a':1}},
                                   {'batchSize':0,'singleBatch':True}]):
        command={'explain':{'find':collection,'filter':predicate,'hint':{'$natural':1},**options}}
        if level is not None:command['verbosity']=level
        yield ['scan',collection,level,index,repr(options)],command
    for collection, level, identifier in product(['missing','empty','rows'],
            [None,'queryPlanner','executionStats','allPlansExecution'],[-1,0,3,1000]):
        yield ['point',collection,level,identifier],{'explain':{'find':collection,'filter':{'_id':identifier}},**({'verbosity':level} if level else {})}
    for options in [{'writeConcern':{'w':2}}, {'readConcern':{'level':'majority'}},
                    {'maxTimeMS':-1}, {'help':True}, {'batchSize':0}, {'unknown':1},
                    {'let':{'x':2},'filter':{'$expr':{'$eq':['$a','$$x']}}}]:
        yield ['nested option',repr(options)],{'explain':{'find':'rows',**options},'verbosity':'queryPlanner'}
    for level, options in product(['queryPlanner','executionStats','allPlansExecution'],[
            {'filter':{'$expr':{'$divide':[1,{'$subtract':['$_id',5]}]}}},
            {'projection':{'answer':{'$divide':[1,{'$subtract':['$_id',5]}]}}},
            {'hint':{'$natural':-1},'filter':{'a':1},'skip':1,'limit':2},
            {'filter':{'a':1},'skip':1,'limit':2,'projection':{'_id':0,'a':1}}]):
        yield ['execution edge',level,repr(options)],{'explain':{'find':'rows','hint':{'$natural':1},**options},'verbosity':level}


def setup(database):
    database.create_collection('empty')
    database.rows.insert_many([{'_id':i,'a':i%4,'text':'Abc' if i%2 else 'xyz',
                               'items':[i%4,2],'obj':[{'x':i%2}]} for i in range(233)])


def observe(rows, reference): pass


def normalized(reply, command):
    """Compare single-plan behavior; physical planner metadata is implementation-specific.

    Timings, build metadata, engine parameters and cache/shape hashes are not
    portable. Mako's general projection executor can implement a projection
    that MongoDB executes with its specialized PROJECTION_SIMPLE stage.
    Every included document/key/result counter remains an exact comparison.
    """
    value=BSON(reply).decode()
    if not value['ok']:return value
    planner=value['queryPlanner'];plan=planner['winningPlan']
    assert value['explainVersion']=='1'
    assert planner['namespace']==f"explain_checks.{command['explain']['find']}"
    assert planner['indexFilterSet'] is False and plan['isCached'] is False
    assert planner['rejectedPlans']==[]
    assert isinstance(planner['optimizationTimeMillis'],int) and planner['optimizationTimeMillis']>=0
    expected={**command['explain'],'$db':'explain_checks'}
    assert BSON.encode(value['command'])==BSON.encode(expected),(value['command'],expected)

    def stage(node, execution=False):
        name=node['stage']
        result={'stage':'PROJECTION' if name in ['PROJECTION_SIMPLE','PROJECTION_DEFAULT'] else name}
        for key in ['filter','direction','keyPattern','indexName','indexBounds','isMultiKey','isUnique',
                    'isSparse','isPartial','indexVersion','skipAmount','limitAmount','transformBy']:
            if key in node:result[key]=node[key]
        if name=='SORT':
            result.update({key:node[key] for key in ['sortPattern','memLimit','type']})
        if execution:
            result['nReturned']=node['nReturned']
            assert isinstance(result['nReturned'],int) and result['nReturned']>=0
            for key in ['docsExamined','keysExamined']:
                if key in node:
                    assert isinstance(node[key],int) and node[key]>=0
                    result[key]=node[key]
            if name=='SORT':
                assert isinstance(node['usedDisk'],bool)
                for key in ['spills','spilledDataStorageSize']:
                    assert isinstance(node[key],int) and node[key]>=0
                result.update({key:node[key] for key in ['usedDisk','spills','spilledDataStorageSize']})
        if 'inputStage' in node:result['inputStage']=stage(node['inputStage'],execution)
        return result

    result={'parsedQuery':planner['parsedQuery'],'winningPlan':stage(plan)}
    level=command.get('verbosity') or 'allPlansExecution'
    assert ('executionStats' in value)==(level!='queryPlanner')
    if 'executionStats' in value:
        stats=value['executionStats']
        assert isinstance(stats['executionSuccess'],bool)
        assert isinstance(stats['executionTimeMillis'],int) and stats['executionTimeMillis']>=0
        result['execution']={key:stats[key] for key in ['executionSuccess','nReturned','totalKeysExamined','totalDocsExamined']}
        result['execution']['stages']=stage(stats['executionStages'],True)
        if not stats['executionSuccess']:
            assert stats['failed'] is True
            result['execution'].update(errorCode=stats['errorCode'],errorMessage=stats['errorMessage'])
        assert ('allPlansExecution' in stats)==(level=='allPlansExecution')
        if level=='allPlansExecution':assert stats['allPlansExecution']==[]
    def comparable(value):
        if isinstance(value,dict):return {key:comparable(child) for key,child in value.items()}
        if isinstance(value,list):return [comparable(child) for child in value]
        if value is None or type(value) in [bool,str,int] or isinstance(value,Int64):return value
        # Exotic BSON scalars, including NaN, need stable equality and must be
        # JSON-serializable in captures. A tuple cannot equal a BSON array.
        return ('BSON scalar',BSON.encode({'value':value}).hex())
    return comparable(result)


def explain_envelopes(addresses, client):
    from transaction_command_raw_cases import wire_command
    cases=list(envelope_requests());expected=None
    for address in reversed(addresses):
        rows=[]
        try:
            for case,command in cases:
                row={'case':case,'command':command.hex()};rows.append(row)
                row['reply']=wire_command(address,command).hex()
        finally:observe(rows,expected is None)
        actual=[row['reply'] for row in rows]
        if expected is not None:
            differences=[(cases[i][0],left,right) for i,(left,right) in enumerate(zip(actual,expected,strict=True)) if left!=right]
            assert not differences,differences[:15]
        expected=actual
    return len(cases)


def explain_wire(addresses, client):
    from aggregate_cases import compare
    from compression_cases import summary
    from compression_wire import connection, compressed, document, receive
    from connection_diagnostic_wire_cases import requests as wire_requests
    from transaction_generic_wire_cases import frame
    cases=list(wire_requests(('explain',)))
    for algorithm, flags, fields in product([1,2,3],[0,1,2,3],[
            {},{'help':True},{'readConcern':{'level':'majority'}},
            {'lsid':SID,'txnNumber':Int64(1)}]):
        name={1:'snappy',2:'zlib',3:'zstd'}[algorithm]
        hello=document({'hello':1,'compression':[name],'$db':'admin'},request_id=2)
        query=frame(BSON.encode({'explain':{'ping':1},**fields,'$db':'admin'}),flags)
        cases.append(([name,flags,repr(fields)],hello+compressed(query,algorithm)))
    expected=None
    for address in reversed(addresses):
        rows=[];actual=[]
        try:
            for case,encoded in cases:
                row={'case':case,'responses':[]};rows.append(row)
                with connection(address) as wire,wire.makefile('rb') as reader:
                    sent=encoded+document({'explain':{'ping':1},'$db':'admin'},request_id=9998)+document({'ping':1,'$db':'admin'},request_id=9999)
                    row['sent']=sent.hex();wire.sendall(sent)
                    replies=[]
                    while True:
                        reply=receive(reader);assert reply is not None,row
                        row['responses'].append(reply);replies.append(summary(reply))
                        if reply['response_to']==9999:
                            assert BSON(bytes.fromhex(replies[-1]['reply'])).decode()=={'ok':1.0}
                            break
                    assert any(reply['response_to']==9998 for reply in replies)
                    actual.append(replies)
        finally:observe(rows,expected is None)
        compare(actual,expected,[case for case,_ in cases]);expected=actual
    return len(cases)


def explain_find(addresses, client):
    from bulk_write_cases import raw_command
    cases=list(find_requests());expected=None
    for address in reversed(addresses):
        rows=[]
        with client(address) as connection:
            connection.drop_database('explain_checks');db=connection.explain_checks;setup(db)
            before=[BSON.encode(row).hex() for row in db.rows.find({}).sort('_id')]
            try:
                for case,command in cases:
                    row={'case':case,'command':BSON.encode(command).hex()};rows.append(row)
                    reply=raw_command(address,db.name,command)
                    row['reply']=reply.raw.hex()
                    row['normalized']=normalized(reply.raw,command)
            finally:observe(rows,expected is None)
            actual=[row['normalized'] for row in rows]
            after=[BSON.encode(row).hex() for row in db.rows.find({}).sort('_id')]
            assert before==after and sorted(db.list_collection_names())==['empty','rows']
            if expected is not None:
                differences=[(cases[i][0],left,right) for i,(left,right) in enumerate(zip(actual,expected,strict=True)) if left!=right]
                assert not differences,differences[:15]
            expected=actual
            connection.drop_database(db.name)
    return len(cases)
