"""Group expression execution errors across outer and foreign sources."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command


def capture(address, client, rows=None):
    if rows is None: rows=[]
    paths=['a..b','.a','a.','','a.$x','a.$ref']
    with client(address) as connection:
        db=connection.field_path_hint_probe;connection.drop_database(db.name)
        db.samples.insert_one({'_id':0,'a':{}})
        for kind,path,first in product(range(6),paths,[0,101]):
            stages=[{'$project':{'out':'$'+path}},{'$group':{'_id':'$'+path,'n':{'$sum':1}}},
                    {'$sortByCount':'$'+path},{'$unwind':'$'+path},{'$sort':{path:1}},{'$project':{path:1}}]
            command={'aggregate':'samples','pipeline':[stages[kind]],'cursor':{'batchSize':first}}
            row={'case':[kind,path,first],'requests':[],'replies':[],'trace':[]};rows.append(row)
            cursor_id=None;cursor_collection=None
            for _ in range(20):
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

def field_path_hints(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
