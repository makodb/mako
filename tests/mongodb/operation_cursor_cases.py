"""Cursor counters, deferred observation, processing deadlines and truncation."""
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from itertools import product
from time import monotonic, sleep
from bson import BSON
from bulk_write_cases import raw_command
from operation_runtime_cases import run
from session_interrupt_cases import expensive_filter


def observe(rows, reference): pass


def operation_cursor_activity(addresses, client):
    expected=None;database='operation_cursor'
    for address in reversed(addresses):
        captures=[];actual=[];reference=expected is None
        try:
            raw_command(address,database,{'dropDatabase':1})
            assert raw_command(address,database,{'insert':'rows','documents':[{'_id':n} for n in range(10)]})['ok']
            command={'find':'rows','batchSize':0,'comment':'operation-cursor-counter'}
            opened=run(address,database,command,captures,'open');cid=opened['cursor']['id'];created=None;accessed=None
            for size,total,batches in [(0,0,1),(3,3,2),(4,7,3),(10,10,4)]:
                if size:
                    more=run(address,database,{'getMore':cid,'collection':'rows','batchSize':size},captures,['more',size]);assert more['ok']
                stage=run(address,'admin',{'aggregate':1,'pipeline':[{'$currentOp':{'idleCursors':True}},
                    {'$match':{'type':'idleCursor','cursor.originatingCommand.comment':'operation-cursor-counter'}}],'cursor':{}},captures,['idle',size])
                entries=stage['cursor']['firstBatch'];assert len(entries)==(0 if total==10 else 1)
                if not entries:continue
                row=entries[0];cursor=row['cursor'];assert row['ns']==database+'.rows'
                assert row['host'] and row['planSummary']
                assert cursor['cursorId']==cid and cursor['nDocsReturned']==total and cursor['nBatchesReturned']==batches
                assert cursor['originatingCommand']=={**command,'$db':database}
                assert not cursor['noCursorTimeout'] and not cursor['tailable'] and not cursor['awaitData']
                assert isinstance(cursor['createdDate'],datetime) and isinstance(cursor['lastAccessDate'],datetime)
                if created is None:created=cursor['createdDate']
                assert cursor['createdDate']==created and cursor['lastAccessDate']>=created
                if accessed is not None:assert cursor['lastAccessDate']>=accessed
                accessed=cursor['lastAccessDate'];actual.append([total,batches])
            deferred=run(address,'admin',{'aggregate':1,'pipeline':[{'$currentOp':{}},{'$match':{'command.comment':'operation-deferred'}},
                {'$project':{'_id':0,'op':1,'ns':1,'cursor.nDocsReturned':1,'cursor.nBatchesReturned':1}}],
                'cursor':{'batchSize':0},'comment':'operation-deferred'},captures,'deferred')
            assert deferred['cursor']['firstBatch']==[] and deferred['cursor']['id']
            more=run(address,'admin',{'getMore':deferred['cursor']['id'],'collection':'$cmd.aggregate','comment':'operation-deferred'},captures,'deferred more')
            assert more['cursor']['id']==0
            assert more['cursor']['nextBatch']==[{'op':'getmore','ns':'admin.$cmd','cursor':{'nDocsReturned':0,'nBatchesReturned':1}}]
            actual.append(more['cursor']['nextBatch'])
        finally:
            raw_command(address,database,{'dropDatabase':1});observe(captures,reference)
        if expected is not None:assert actual==expected
        expected=actual
    return len(actual)+1


def operation_deadlines(addresses, client):
    expected=None
    for address in reversed(addresses):
        captures=[];actual=[];reference=expected is None
        try:
            for batch,expensive in product([0,101],[False,True]):
                suffix=[{'$set':{'work':1_000_000}},{'$match':expensive_filter()}] if expensive else [{'$project':{'_id':0,'active':1}}]
                first=run(address,'admin',{'aggregate':1,'pipeline':[{'$currentOp':{}},{'$match':{'command.comment':'operation-deadline'}}]+suffix,
                    'cursor':{'batchSize':batch},'comment':'operation-deadline','maxTimeMS':30},captures,[batch,expensive,'open'])
                reply=first
                if batch==0:
                    assert first['ok'] and first['cursor']['id']
                    sleep(.3)
                    command={'getMore':first['cursor']['id'],'collection':'$cmd.aggregate','comment':'operation-deadline'}
                    with ThreadPoolExecutor(max_workers=1) as executor:
                        started=monotonic();pending=executor.submit(raw_command,address,'admin',command)
                        while not pending.done() and monotonic()-started<2:sleep(.01)
                        expired=pending.done()
                        if not expired:
                            current=raw_command(address,'admin',{'currentOp':1,'command.comment':'operation-deadline'})
                            for op in current['inprog']:raw_command(address,'admin',{'killOp':1,'op':op['opid']})
                        result=pending.result(timeout=30);reply=BSON(result.raw).decode()
                        captures.append({'case':[batch,expensive,'more'],'command':BSON.encode(command).hex(),'reply':result.raw.hex(),'completed_without_rescue':expired})
                        assert expired,'getMore lost the initial maxTimeMS budget'
                if expensive:
                    assert reply['code']==50,(batch,reply)
                    actual.append([batch,expensive,reply['code'],reply['codeName'],reply['errmsg']])
                    if batch==0:
                        missing=run(address,'admin',command,captures,'expired cursor removed');assert missing['code']==43
                else:
                    assert reply['ok'];rows=reply['cursor']['nextBatch' if batch==0 else 'firstBatch'];assert rows==[{'active':True}]
                    actual.append([batch,expensive,rows])
        finally:observe(captures,reference)
        if expected is not None:assert actual==expected,(actual,expected)
        expected=actual
    return len(actual)


def operation_truncation(addresses, client):
    expected=None
    for address in reversed(addresses):
        captures=[];actual=[];reference=expected is None
        try:
            for truncate,location,length,text in product([False,True],['let','comment'],[0,700,800,850,900,950,1000,1100,2000],['x','é']):
                command={'aggregate':1,'pipeline':[{'$currentOp':{'truncateOps':truncate}},{'$match':{'command.comment.marker':'operation-truncation'}},
                    {'$project':{'_id':0,'command':1}}],'cursor':{},'comment':{'marker':'operation-truncation'}}
                if location=='let':command['let']={'padding':text*length}
                else:command['comment']['padding']=text*length
                reply=run(address,'admin',command,captures,[truncate,location,length,text]);assert reply['ok']
                rows=reply['cursor']['firstBatch'];assert len(rows)==1 and reply['cursor']['id']==0
                reported=rows[0]['command'];actual.append(BSON.encode(reported).hex())
                if not truncate:assert reported=={**command,'$db':'admin'}
                assert reported['comment']==command['comment']
        finally:observe(captures,reference)
        if expected is not None:assert actual==expected,[(i,a,b) for i,(a,b) in enumerate(zip(actual,expected)) if a!=b][:5]
        expected=actual
    return len(actual)
