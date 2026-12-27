"""sortByCount operand validation, expansion boundaries, values and cursors."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command

def capture(address,client,rows=None):
    if rows is None:rows=[]
    operands=[None,0,1,True,[],{},'$','x','$k','$$ROOT','$$missing','$a..b',
              {'$literal':1},{'key':'$k'},{'$unknown':'$k'},{'$divide':[1,0]},
              {'$add':[1,2]},{'$size':'$a'},{'$literal':None},
              {'$cond':[True,'$k',{'$divide':[1,0]}]},
              {'$cond':[False,'$k',{'$divide':[1,0]}]},'$missing']
    with client(address) as connection:
        db=connection.sort_by_count_probe;connection.drop_database(db.name)
        db.create_collection('empty')
        db.rows.insert_many([{'_id':0,'k':1,'a':[1,2]},{'_id':1,'k':1,'a':[1]},
                             {'_id':2,'k':2,'a':[]},{'_id':3,'k':None,'a':[1,2]},
                             {'_id':4,'a':None},{'_id':5,'k':'x','a':[1]}])
        cases=[]
        for collection,index,first in product(['missing','empty','rows'],range(len(operands)),[0,101]):
            cases.append(([collection,index,first],collection,
                          [{'$sortByCount':operands[index]},{'$sort':{'_id':1}}],first))
        for length,first in product([499,500,501,999,1000,1001],[0,101]):
            cases.append((['length',length,first],'empty',[{'$sortByCount':'$k'}]*length,first))
        for case,collection,pipeline,first in cases:
            command={'aggregate':collection,'pipeline':pipeline,'cursor':{'batchSize':first}}
            row={'case':case,'requests':[],'replies':[],'trace':[]};rows.append(row);cursor_id=None
            for step in range(20):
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
                    row['trace'].append([bool(cursor_id),[BSON.encode(d).hex() for d in cursor.get('firstBatch',cursor.get('nextBatch'))]])
                    if not cursor_id:break
                command={'getMore':cursor_id,'collection':collection,'batchSize':max(first,1)}
            else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]
def observe(rows,reference):pass

def sort_by_count_cases(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
