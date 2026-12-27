"""Field order, empty joins and index-path writes for coalesced lookup/unwind."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.lookup_unwind_shapes
        connection.drop_database(db.name)
        db.rows.insert_many([
            {'_id':0,'pre':0,'key':1,'a':{'x':1,'joined':'old','z':2},'joined':'old','post':1},
            {'_id':1,'pre':0,'key':1,'a':[1,2],'joined':{'old':1},'post':1}])
        db.foreign.insert_many([{'_id':i,'key':1,'payload':i} for i in range(3)])
        db.create_collection('empty')
        cases=product(['joined','a.joined'],[None,'pos','joined','joined.i','a','a.joined.i'],['foreign','empty'],[False,True],['basic','pipeline','uncorrelated'],[0,1,101])
        for output,index,foreign,preserve,mode,first in cases:
            spec={'from':foreign,'as':output}
            if mode!='uncorrelated':spec.update(localField='key',foreignField='key')
            if mode!='basic':spec['pipeline']=[]
            unwind={'path':'$'+output,'preserveNullAndEmptyArrays':preserve}
            if index is not None:unwind['includeArrayIndex']=index
            command={'aggregate':'rows','pipeline':[{'$lookup':spec},{'$unwind':unwind}],'cursor':{'batchSize':first}}
            row={'case':[output,index,foreign,preserve,mode,first],'requests':[],'replies':[],'trace':[]};rows.append(row);cursor_id=None
            for step in range(12):
                row['requests'].append(BSON.encode(command).hex())
                reply=raw_command(address,db.name,command);row['replies'].append(reply.raw.hex());body=BSON(reply.raw).decode()
                if not body['ok']:
                    if body['code']==43:
                        assert cursor_id is not None and body['errmsg']==f'cursor id {cursor_id} not found'
                        body['errmsg']='cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error',body])
                    if cursor_id is None or body['code']==43:break
                else:
                    cursor=body['cursor'];cursor_id=cursor['id'];documents=cursor.get('firstBatch',cursor.get('nextBatch'))
                    row['trace'].append([bool(cursor_id),[BSON.encode(document).hex() for document in documents]])
                    if not cursor_id:break
                command={'getMore':cursor_id,'collection':'rows','batchSize':max(first,1)}
            else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]
def observe(rows,reference):pass

def lookup_unwind_shapes(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);traces=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,trace,wanted in zip(rows,traces,expected,strict=True) if trace!=wanted]
            assert not differences,(len(differences),differences[:20])
        expected=traces
    return len(expected)
