"""Live operation ownership, cancellation, and collectionless pipeline behavior."""
from concurrent.futures import ThreadPoolExecutor
from itertools import product
from time import monotonic, sleep
from bson import BSON, Binary
from bulk_write_cases import raw_command
from session_interrupt_cases import expensive_filter


def observe(rows, reference): pass


def run(address, database, command, captures, label):
    reply=raw_command(address,database,command)
    captures.append({'case':label,'database':database,'command':BSON.encode(command).hex(),'reply':reply.raw.hex()})
    return BSON(reply.raw).decode()


def operation_cancellation(addresses, client):
    expected=None; query=expensive_filter(); database='operation_runtime'
    bases=[(database,{'find':'rows','filter':query}),
           (database,{'count':'rows','query':query}),
           (database,{'distinct':'rows','key':'_id','query':query}),
           (database,{'aggregate':'rows','pipeline':[{'$match':query}],'cursor':{}}),
           (database,{'update':'rows','updates':[{'q':query,'u':{'$set':{'changed':True}},'multi':True}]}),
           (database,{'delete':'rows','deletes':[{'q':query,'limit':0}]}),
           (database,{'findAndModify':'rows','query':query,'update':{'$set':{'changed':True}}}),
           ('admin',{'bulkWrite':1,'ops':[{'update':0,'filter':query,'updateMods':{'$set':{'changed':True}},'multi':True}],'nsInfo':[{'ns':database+'.rows'}]}),
           (database,{'getMore':None,'collection':'rows'})]
    for address in reversed(addresses):
        captures=[]; actual=[]; reference=expected is None
        try:
            raw_command(address,database,{'dropDatabase':1})
            documents=[{'_id':n,'work':1_000_000} for n in range(100)]
            assert raw_command(address,database,{'insert':'rows','documents':documents})['ok']
            with ThreadPoolExecutor(max_workers=1) as executor:
                for session in [False,True]:
                    metadata={'lsid':{'id':Binary(bytes([209])*16,4)}} if session else {}
                    for index,(db,base) in enumerate(bases):
                        name=next(iter(base)); marker=f'operation-runtime-{session}-{name}'
                        if name=='getMore':
                            opened=run(address,database,{'find':'rows','filter':query,'batchSize':0,'comment':marker,**metadata},captures,[session,name,'open'])
                            assert opened['ok'];base={**base,'getMore':opened['cursor']['id']}
                        command={**base,'comment':marker,**metadata}
                        pending=executor.submit(raw_command,address,db,command)
                        until=monotonic()+10
                        while monotonic()<until and not pending.done():
                            current=raw_command(address,'admin',{'currentOp':1,'command.comment':marker})
                            if current.get('inprog'):break
                            sleep(.01)
                        else:raise AssertionError(('operation never observed',command,dict(pending.result()) if pending.done() else None))
                        sleep(.2)
                        current=run(address,'admin',{'currentOp':1,'command.comment':marker},captures,[session,name,'currentOp'])
                        stage=run(address,'admin',{'aggregate':1,'pipeline':[{'$currentOp':{}},{'$match':{'command.comment':marker}}],'cursor':{}},captures,[session,name,'stage'])
                        assert len(current['inprog'])==1 and len(stage['cursor']['firstBatch'])==1
                        op=current['inprog'][0]; stage_op=stage['cursor']['firstBatch'][0]
                        assert op['opid']==stage_op['opid'] and op['command']==stage_op['command']
                        assert op['active'] and op['isFromUserConnection'] and op['threaded']
                        assert op['microsecs_running']>=op['secs_running']*1_000_000
                        assert ('lsid' in op)==session
                        if session:assert op['lsid']['id']==metadata['lsid']['id']
                        killed=run(address,'admin',{'killOp':1,'op':(op if index%2 else stage_op)['opid']},captures,[session,name,'kill'])
                        reply=pending.result(timeout=30)
                        captures.append({'case':[session,name,'interrupted'],'command':BSON.encode(command).hex(),'reply':reply.raw.hex()})
                        assert killed=={'info':'attempting to kill op','ok':1.0}
                        assert reply['code']==11601,(name,dict(reply))
                        diagnostic=op['command'].copy()
                        if name=='getMore':
                            diagnostic['getMore']=0
                            cursor=op['cursor']
                            assert cursor['cursorId']==base['getMore'] and cursor['operationUsingCursorId']==op['opid']
                            assert cursor['nDocsReturned']==0 and cursor['nBatchesReturned']==1
                            missing=run(address,database,command,captures,[session,name,'missing']);assert missing['code']==43
                        actual.append([session,name,op['op'],op['ns'],BSON.encode(diagnostic).hex()])
                        gone=run(address,'admin',{'currentOp':1,'command.comment':marker},captures,[session,name,'gone']);assert gone['inprog']==[]
            stored=run(address,database,{'find':'rows','sort':{'_id':1}},captures,'stored')
            assert stored['cursor']['firstBatch']==documents
        finally:
            raw_command(address,database,{'dropDatabase':1});observe(captures,reference)
        if expected is not None:assert actual==expected,(actual,expected)
        expected=actual
    return len(actual)


def operation_pipeline(addresses, client):
    expected=None
    for address in reversed(addresses):
        captures=[];actual=[];reference=expected is None
        try:
            base=[{'$currentOp':{}},{'$match':{'command.comment':'operation-pipeline'}},
                  {'$project':{'_id':0,'values':{'$literal':[3,1,2]}}},{'$unwind':'$values'}]
            suffixes=[[],[{'$sort':{'values':1}}],[{'$limit':2}],[{'$skip':1}],
                      [{'$group':{'_id':None,'sum':{'$sum':'$values'},'all':{'$push':'$values'}}}],[{'$count':'n'}]]
            for index,(suffix,batch) in enumerate(product(suffixes,[0,1,2,101])):
                first=run(address,'admin',{'aggregate':1,'pipeline':base+suffix,'cursor':{'batchSize':batch},'comment':'operation-pipeline'},captures,[index,'open'])
                assert first['ok'];cursor=first['cursor'];cid=cursor['id'];batches=[cursor['firstBatch']];live=[bool(cid)]
                while cid:
                    more=run(address,'admin',{'getMore':cid,'collection':'$cmd.aggregate','batchSize':1,'comment':'operation-pipeline'},captures,[index,len(batches)])
                    assert more['ok'];cid=more['cursor']['id'];batches.append(more['cursor']['nextBatch']);live.append(bool(cid));assert len(batches)<10
                actual.append([[[BSON.encode(row).hex() for row in batch] for batch in batches],live])
        finally:observe(captures,reference)
        if expected is not None:assert actual==expected,(actual,expected)
        expected=actual
    return len(actual)
