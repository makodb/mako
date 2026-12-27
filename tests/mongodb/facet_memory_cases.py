"""Facet output memory limits before a reducing projection."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command


def capture(address,client,rows=None):
    if rows is None:rows=[]
    counts=[16,99,100,101]
    operands=[{'a':[{'$project':{'_id':0,'payload':['$pad']*count}}]} for count in counts]
    with client(address) as connection:
        db=connection.facet_memory_probe;connection.drop_database(db.name)
        db.rows.insert_one({'_id':0,'pad':'x'*(1024*1024)})
        for index,disk,first in product(range(len(operands)),[False,True],[0,101]):
            collection='rows'
            command={'aggregate':collection,'pipeline':[{'$facet':operands[index]},{'$project':{'_id':0,'ok':{'$literal':1}}}],'allowDiskUse':disk,'cursor':{'batchSize':first}}
            row={'case':[counts[index],disk,first],'requests':[],'replies':[],'trace':[]};rows.append(row);cursor_id=None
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
                    cursor=body['cursor'];cursor_id=cursor['id']
                    assert cursor['ns']==db.name+'.'+collection
                    row['trace'].append([bool(cursor_id),cursor['ns'],[BSON.encode(d).hex() for d in cursor.get('firstBatch',cursor.get('nextBatch'))]])
                    if not cursor_id:break
                command={'getMore':cursor_id,'collection':collection,'batchSize':max(first,1)}
            else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]
def observe(rows,reference):pass

def facet_memory(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
