"""Explain sorted merges over disjoint secondary-index point prefixes."""
from itertools import product
from bson import BSON, Int64
from bulk_write_cases import raw_command


def scenarios():
    return product(range(3),range(3),range(3),range(3),range(2),range(3),range(2),[1,-1])


def setup(ki,oi,state):
    patterns=[{'p':1,'k':1},{'p':-1,'k':-1},{'p':1,'q':1,'k':-1}]
    options=[{}, {'sparse':True}, {'partialFilterExpression':{'m':1}}]
    documents=[]
    if state:
        for i,(k,p,q) in enumerate(zip([3,1,2,1,4,2,5,0],[0,2,1,2,0,2,0,1],[1,3,2,1,3,1,2,3],strict=True)):
            documents.append({'_id':i,'k':k,'p':[0,2] if state==2 and i in [0,3,5] else p,
                              'q':q,'m':0 if i==4 else 1,'v':i})
    index={'key':patterns[ki],'name':'candidate',**options[oi]}
    commands=[{'create':'rows'}]
    if documents:commands.append({'insert':'rows','documents':list(reversed(documents))})
    commands.append({'createIndexes':'rows','indexes':[index]})
    return index,commands


def capture(address,client,rows=None):
    if rows is None:rows=[]
    verbosities=['queryPlanner','executionStats','allPlansExecution']
    with client(address) as connection:
        db=connection.index_merge_explain_probe;previous=None
        for ki,oi,state,qi,pi,vi,paging,direction in scenarios():
            if previous!=(ki,oi,state):
                connection.drop_database(db.name)
                index,commands=setup(ki,oi,state)
                replies=[raw_command(address,db.name,command).raw.hex() for command in commands]
                assert all(BSON(bytes.fromhex(raw)).decode()['ok']==1 for raw in replies)
                previous=(ki,oi,state)
            query={'p':{'$in':[0,2]},'m':1}
            if ki==2:query['q']={'$in':[1,3]}
            if qi==1:query['k']={'$gte':1,'$lt':4}
            if qi==2:query['$expr']=False
            find={'find':'rows','filter':query,'hint':'candidate','sort':{'k':direction},'batchSize':1000}
            if pi:find['projection']={'_id':1,'p':1,'k':1,'out':{'$add':['$v',1]}}
            if paging:find.update(skip=1,limit=2)
            command={'explain':find,'verbosity':verbosities[vi]}
            rows.append({'case':[ki,oi,state,qi,pi,vi,paging,direction],'index':BSON.encode(index).hex(),
                         'setup':replies,'command':BSON.encode(command).hex(),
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
    assert planner['namespace']=='index_merge_explain_probe.rows'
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
                'indexVersion','direction','indexBounds','skipAmount','limitAmount','transformBy','sortPattern','inputStage','inputStages'}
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
            elif key=='inputStages':result[key]=[stage(item,execution) for item in child]
            elif key in ['filter','keyPattern','multiKeyPaths','indexBounds','transformBy','sortPattern']:result[key]=bson(child)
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
    command=value['command'];assert command['$db']=='index_merge_explain_probe'
    if 'executionStats' in value:
        stats=value['executionStats']
        assert type(stats['executionTimeMillis']) in (int,Int64) and stats['executionTimeMillis']>=0
        result['executionStats']={key:(stage(child,True,True) if key=='executionStages' else child)
             for key,child in stats.items() if key!='executionTimeMillis'}
    return result


def index_merge_explain(addresses,client):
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
