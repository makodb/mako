"""Multikey secondary explain observations, including persistent path metadata."""
from itertools import product
from bson import BSON, Int64
from bulk_write_cases import raw_command


def scenarios():
    return product(range(3),range(3),range(3),range(8),range(2),range(3),range(2))


def setup(ki,oi,state):
    field='a.k' if ki==2 else 'k'
    patterns=[{'k':1},{'p':1,'k':-1},{'a.k':1,'a.z':1}]
    options=[{}, {'sparse':True}, {'partialFilterExpression':{'m':1}}]
    values=[None,[],[1,1,3],[2,3],1,4,[None,5],[[1,2],2],[0,6]]
    documents=[{'_id':0,'p':0,'m':1,'v':0}]
    array_ids=[]
    for i,value in enumerate(values,1):
        row={'_id':i,'p':i%2,'m':0 if i==9 else 1,'v':i}
        if isinstance(value,list):array_ids.append(i)
        if ki==2:
            row['a']=([{'k':item,'z':j%2} for j,item in enumerate(value)]
                      if isinstance(value,list) else {'k':value,'z':i%2})
        else:row['k']=value
        documents.append(row)
    spec={'key':patterns[ki],'name':'candidate',**options[oi]}
    commands=[{'create':'rows'},{'insert':'rows','documents':list(reversed(documents))},
              {'createIndexes':'rows','indexes':[spec]}]
    if state:
        predicate={'_id':{'$in':array_ids}} if state==1 else {}
        commands.append({'delete':'rows','deletes':[{'q':predicate,'limit':0}]})
    return spec,commands,field


def capture(address,client,rows=None):
    if rows is None:rows=[]
    verbosities=['queryPlanner','executionStats','allPlansExecution']
    with client(address) as connection:
        db=connection.index_multikey_explain_probe;previous=None
        for ki,oi,state,qi,pi,vi,paging in scenarios():
            if previous!=(ki,oi,state):
                connection.drop_database(db.name)
                spec,commands,field=setup(ki,oi,state)
                setup_replies=[raw_command(address,db.name,command).raw.hex() for command in commands]
                assert all(BSON(bytes.fromhex(raw)).decode()['ok']==1 for raw in setup_replies)
                previous=(ki,oi,state)
            queries=[{}, {field:2}, {field:None}, {field:{'$in':[1,3]}},
                     {field:{'$gt':1}}, {'p':1,field:2}, {field:{'$exists':False}}, {'$expr':False}]
            projections=[None,{'_id':1,'out':{'$add':['$v',1]}}]
            find={'find':'rows','filter':{**queries[qi],'m':1},'hint':'candidate','batchSize':1000}
            if projections[pi] is not None:find['projection']=projections[pi]
            if paging:find.update(skip=1,limit=2)
            command={'explain':find,'verbosity':verbosities[vi]}
            rows.append({'case':[ki,oi,state,qi,pi,vi,paging],'index':BSON.encode(spec).hex(),
                         'setup':setup_replies,'command':BSON.encode(command).hex(),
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
    assert planner['namespace']=='index_multikey_explain_probe.rows'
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
                'indexVersion','direction','indexBounds','skipAmount','limitAmount','transformBy','inputStage'}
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
    command=value['command'];assert command['$db']=='index_multikey_explain_probe'
    if 'executionStats' in value:
        stats=value['executionStats']
        assert type(stats['executionTimeMillis']) in (int,Int64) and stats['executionTimeMillis']>=0
        result['executionStats']={key:(stage(child,True,True) if key=='executionStages' else child)
             for key,child in stats.items() if key!='executionTimeMillis'}
    return result


def index_multikey_explain(addresses,client):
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
