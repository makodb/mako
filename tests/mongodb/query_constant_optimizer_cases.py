"""Constant predicates across transforms and stages with observable failures."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command

def capture(address,client,rows=None):
    if rows is None:rows=[]
    prefixes={
        'set':[{'$set':{'value':{'$divide':[1,'$den']}}}],
        'project':[{'$project':{'value':{'$divide':[1,'$den']}}}],
        'replace':[{'$replaceWith':{'$mergeObjects':['$$ROOT',{'value':{'$divide':[1,'$den']}}]}}],
        'sort':[{'$sort':{'a':1,'b':1}}],
        'limit_set':[{'$limit':1},{'$set':{'value':{'$divide':[1,'$den']}}}],
        'unwind_set':[{'$unwind':'$a'},{'$set':{'value':{'$divide':[1,'$den']}}}],
    }
    filters={
        'false':{'$alwaysFalse':1},'true':{'$alwaysTrue':1},
        'expr_false':{'$expr':False},'empty_in':{'_id':{'$in':[]}},
        'and_false':{'$and':[{'den':1},{'$alwaysFalse':1}]},
        'or_false':{'$or':[{'den':1},{'$alwaysFalse':1}]},
    }
    with client(address) as connection:
        db=connection.query_constant_optimizer;connection.drop_database(db.name)
        for bad in [None,0]:
            db['r'+str(bad)].insert_many([{'_id':i,'den':0 if bad==i else 1,'a':[1,2],'b':[3,4]} for i in range(2)])
        for bad,kind,filter_kind,first in product([None,0],prefixes,filters,[0,101]):
            collection='r'+str(bad)
            command={'aggregate':collection,'pipeline':prefixes[kind]+[{'$match':filters[filter_kind]}],'cursor':{'batchSize':first}}
            row={'case':[bad,kind,filter_kind,first],'requests':[],'replies':[],'trace':[]};rows.append(row);cursor_id=None
            for step in range(15):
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

def query_constant_optimizers(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
