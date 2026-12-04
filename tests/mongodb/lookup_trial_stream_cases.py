"""Foreign trial error windows with streaming lookup/unwind and cached plans."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command


def capture(address, client, rows=None):
    if rows is None: rows=[]
    with client(address) as connection:
        db=connection.lookup_trial_stream_probe
        for source,bad,warm,first in product(['collection','lookup','keyed'],[0,31,32,100,101,102,199],[0,2],[0,1]):
            connection.drop_database(db.name)
            documents=[{'_id':i,'g':0,'den':1 if warm or i!=bad else 0} for i in range(200)]
            db.samples.insert_many(documents);db.outer.insert_one({'_id':0,'g':0})
            pipeline=[{'$project':{'v':{'$divide':[1,'$den']}}}];collection='samples'
            if source!='collection':
                lookup={'from':'samples','pipeline':pipeline,'as':'joined'}
                if source=='keyed':lookup.update(localField='g',foreignField='g')
                collection='outer';pipeline=[{'$lookup':lookup},{'$unwind':'$joined'}]
            warm_replies=[]
            for _ in range(warm):
                command={'aggregate':collection,'pipeline':pipeline,'cursor':{'batchSize':1000}}
                reply=raw_command(address,db.name,command);body=BSON(reply.raw).decode()
                assert body['ok'] and not body['cursor']['id']
                warm_replies.append([BSON.encode(command).hex(),reply.raw.hex()])
            if warm:db.samples.update_one({'_id':bad},{'$set':{'den':0}})
            command={'aggregate':collection,'pipeline':pipeline,'cursor':{'batchSize':first}}
            row={'case':[source,bad,warm,first],'warm_replies':warm_replies,'requests':[],'replies':[],'trace':[]};rows.append(row)
            cursor_id=None;cursor_collection=None
            for _ in range(205):
                row['requests'].append(BSON.encode(command).hex());reply=raw_command(address,db.name,command)
                row['replies'].append(reply.raw.hex());body=BSON(reply.raw).decode()
                if not body['ok']:
                    if body['code']==43:
                        assert cursor_id is not None and body['errmsg']==f'cursor id {cursor_id} not found'
                        body['errmsg']='cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error',body])
                    if cursor_id is None or body['code']==43:break
                else:
                    cursor=body['cursor'];cursor_id=cursor['id'];assert cursor['ns'].startswith(db.name+'.')
                    cursor_collection=cursor['ns'][len(db.name)+1:]
                    row['trace'].append([bool(cursor_id),cursor['ns'],[BSON.encode(d).hex() for d in cursor.get('firstBatch',cursor.get('nextBatch'))]])
                    if not cursor_id:break
                command={'getMore':cursor_id,'collection':cursor_collection,'batchSize':max(first,1)}
            else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]
def observe(rows,reference):pass

def lookup_trial_stream(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
