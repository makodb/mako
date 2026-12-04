"""Facet stage parsing, branch results and deferred cursor execution."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command


def specifications():
    simple={'out':[]}
    values=[None,1,[],{}, {'out':None},{'out':{}},{'out':[1]},{'out':[{}]},
            {'out':[{'$unknown':{}}]},simple,{'out':[{'$match':{}}]},
            {'':[]},{'a.b':[]},{'$a':[]},{'a':[],'b':[]},
            {'n':[{'$count':'n'}],'rows':[{'$sort':{'_id':1}},{'$limit':2}]},
            {'m':[{'$match':{'v':{'$gte':0}}},{'$project':{'_id':1,'v':1}}]},
            {'g':[{'$sortByCount':'$v'},{'$sort':{'_id':1}}]},
            {'b':[{'$bucket':{'groupBy':'$v','boundaries':[0,5,10],'default':'other'}}]},
            {'u':[{'$unwind':{'path':'$items','preserveNullAndEmptyArrays':True}},{'$project':{'_id':1,'items':1}}]},
            {'l':[{'$lookup':{'from':'foreign','localField':'v','foreignField':'v','as':'join'}},{'$sort':{'_id':1}}]},
            {'out':[{'$facet':simple}]}, {'out':[{'$out':'copy'}]},
            {'out':[{'$merge':'copy'}]}, {'out':[{'$collStats':{}}]},
            {'out':[{'$indexStats':{}}]}, {'out':[{'$planCacheStats':{}}]},
            {'out':[{'$currentOp':{}}]}, {'out':[{'$documents':[{'x':1}]}]},
            {'out':[{'$geoNear':{'near':[0,0],'distanceField':'d'}}]},
            {'out':[{'$changeStream':{}}]},
            {'out':[{'$lookup':{'from':'foreign','pipeline':[{'$facet':simple}],'as':'join'}}]},
            {'out':[{'$project':{'v':{'$divide':[1,0]}}}]},
            {'out':[{'$project':{'v':{'$divide':[1,'$v']}}}]},
            {'out':[{'$limit':1}],'bad':[{'$project':{'v':{'$divide':[1,'$v']}}}]},
            {'bad':[{'$project':{'v':{'$divide':[1,'$v']}}}],'out':[{'$limit':1}]},
            {'out':[{'$limit':0}]}, {'out':[{'$skip':-1}]},
            {'out':[{'$group':{'_id':None,'sum':{'$sum':'$v'}}}]},
            {'out':[{'$match':{'_id':{'$lt':0}}}]},
            {'out':[{'$replaceWith':'$v'}]}]
    return values


def capture(address,client,rows=None):
    if rows is None:rows=[]
    operands=specifications()
    with client(address) as connection:
        db=connection.facet_stage_probe;connection.drop_database(db.name);db.create_collection('empty')
        db.rows.insert_many([{'_id':i,'v':v,'items':[i,i+1]} for i,v in enumerate([0,1,4,5,7,9])])
        db.mixed.insert_many([{'_id':i,'v':v} for i,v in enumerate([-1,0,1,9,10,11,None,'x'])]+[{'_id':99}])
        db.foreign.insert_many([{'_id':i,'v':i} for i in range(12)])
        for collection,index,first in product(['missing','empty','rows','mixed'],range(len(operands)),[0,1,101]):
            command={'aggregate':collection,'pipeline':[{'$facet':operands[index]}],'cursor':{'batchSize':first}}
            row={'case':[collection,index,first],'requests':[],'replies':[],'trace':[]};rows.append(row);cursor_id=None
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


def facet_stage_cases(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
