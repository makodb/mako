"""Observe indexed explain error phases and execution counters."""
from itertools import product
from bson import BSON, Int64
from bulk_write_cases import raw_command


def scenarios():
    return product(range(4),range(3),range(5),range(2),range(2),range(3),range(2))


def setup(kind,state):
    patterns=[{'k':1},{'p':1,'k':-1},{'k':'hashed'},{'k':1}]
    documents=[]
    values=[1,2,3,4] if state==1 else [0,'bad',[1,2],None]
    if state:
        for i,(k,value) in enumerate(zip([0.1,2.1,2.9,3.1],values,strict=True)):
            documents.append({'_id':i,'p':i%2,'k':[k,k+1] if kind==3 else k,
                              'm':1,'v':value,'r':'[' if state==2 and i==0 else '^a'})
    index={'key':patterns[kind],'name':'candidate'}
    commands=[{'create':'rows'}]
    if documents:commands.append({'insert':'rows','documents':documents})
    commands.append({'createIndexes':'rows','indexes':[index]})
    return index,commands


def capture(address,client,rows=None):
    if rows is None:rows=[]
    expressions=[{'$divide':[1,'$v']},{'$add':['$v',1]},{'$ln':'$v'},
                 {'$regexFind':{'input':'abc','regex':'$r'}},{'$arrayElemAt':['$v',0]}]
    verbosities=['queryPlanner','executionStats','allPlansExecution']
    with client(address) as connection:
        db=connection.index_secondary_explain_error_probe;previous=None
        for kind,state,ei,bounded,location,vi,paging in scenarios():
            if previous!=(kind,state):
                connection.drop_database(db.name)
                index,commands=setup(kind,state)
                replies=[raw_command(address,db.name,command).raw.hex() for command in commands]
                assert all(BSON(bytes.fromhex(raw)).decode()['ok']==1 for raw in replies)
                previous=(kind,state)
            query={'m':1}
            if bounded:query['k']=2.1
            find={'find':'rows','filter':query,'hint':'candidate','batchSize':1000}
            if location:query['$expr']=expressions[ei]
            else:find['projection']={'_id':1,'out':expressions[ei]}
            if paging:find.update(skip=1,limit=1)
            command={'explain':find,'verbosity':verbosities[vi]}
            rows.append({'case':[kind,state,ei,bounded,location,vi,paging],
                         'index':BSON.encode(index).hex(),'setup':replies,
                         'command':BSON.encode(command).hex(),
                         'explain':raw_command(address,db.name,command).raw.hex(),
                         'find':raw_command(address,db.name,find).raw.hex()})
        connection.drop_database(db.name)
    return rows


def normalized(raw):
    """Retain plan stages, BSON expressions, bounds and deterministic work counts.

    Timing, yields, server/build metadata, engine parameters and cache/shape
    hashes depend on the server process. Original replies retain those fields.
    """
    value=BSON(bytes.fromhex(raw)).decode()
    if not value['ok']:return {'error':raw}
    planner=value['queryPlanner']
    assert value['explainVersion']=='1'
    assert planner['namespace']=='index_secondary_explain_error_probe.rows'
    assert planner['indexFilterSet'] is False
    assert planner['rejectedPlans']==[]
    assert type(planner['optimizationTimeMillis']) in (int,Int64) and planner['optimizationTimeMillis']>=0
    ignored_top={'serverInfo','serverParameters','queryShapeHash','ok','explainVersion','queryPlanner','executionStats','command'}
    assert set(value)<=ignored_top,set(value)-ignored_top
    ignored_planner={'namespace','indexFilterSet','parsedQuery','queryHash','planCacheKey','planCacheShapeHash',
                     'optimizationTimeMillis','maxIndexedOrSolutionsReached','maxIndexedAndSolutionsReached',
                     'maxScansToExplodeReached','prunedSimilarIndexes','winningPlan','rejectedPlans'}
    assert set(planner)<=ignored_planner,set(planner)-ignored_planner
    for field in ['maxIndexedOrSolutionsReached','maxIndexedAndSolutionsReached','maxScansToExplodeReached']:
        if field in planner:assert planner[field] is False
    def bson(value):return BSON.encode({'value':value}).hex()
    def stage(node,execution=False,root=False):
        common={'stage','filter','keyPattern','indexName','isMultiKey','multiKeyPaths','isUnique','isSparse','isPartial',
                'indexVersion','direction','indexBounds','skipAmount','limitAmount','transformBy','inputStage','failed'}
        metrics={'nReturned','works','advanced','needTime','isEOF','docsExamined','alreadyHasObj','keysExamined',
                 'seeks','dupsTested','dupsDropped'}
        variable={'executionTimeMillisEstimate','needYield','saveState','restoreState'}
        allowed=common|({'isCached'} if root else set())|(metrics|variable if execution else set())
        assert set(node)<=allowed,(set(node)-allowed,node)
        if root:assert node['isCached'] is False
        result={}
        for key,child in node.items():
            if key in variable:
                assert type(child) in (int,Int64) and child>=0,(key,child)
            elif key=='inputStage':result[key]=stage(child,execution)
            elif key in ['filter','keyPattern','multiKeyPaths','indexBounds','transformBy']:result[key]=bson(child)
            elif key in metrics|{'skipAmount','limitAmount','indexVersion'}:
                assert type(child) in (int,Int64),(key,child)
                result[key]=int(child)
            else:result[key]=child
        if execution:
            assert {'nReturned','works','advanced','needTime','isEOF'}<=set(result)
            assert result['works']>=result['advanced']+result['needTime']
        return result
    result={'parsedQuery':bson(planner['parsedQuery']),'winningPlan':stage(planner['winningPlan'],root=True),
            'command':bson(value['command'])}
    command=value['command'];assert command['$db']=='index_secondary_explain_error_probe'
    if 'executionStats' in value:
        stats=value['executionStats']
        assert type(stats['executionTimeMillis']) in (int,Int64) and stats['executionTimeMillis']>=0
        result['executionStats']={key:(stage(child,True,True) if key=='executionStages' else child)
             for key,child in stats.items() if key!='executionTimeMillis'}
    return result


def index_secondary_explain_error(addresses,client):
    from bson.raw_bson import RawBSONDocument
    from bulk_write_cases import canonical
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client)
        actual=[(normalized(row['explain']),canonical(RawBSONDocument(bytes.fromhex(row['find'])))) for row in rows]
        if expected is not None:
            differences=[{'case':row['case'],'actual':a,'expected':e} for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:8])
        expected=actual
    return len(expected)
