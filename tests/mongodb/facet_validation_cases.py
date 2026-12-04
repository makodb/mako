"""Facet branch names and validation ordering."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command


def specifications():
    return [{'a': []}, {'a': 1}, {'1': []}, {'1': 1}, {'a b': []}, {'a b': 1}, {'a.b': []}, {'a.b': 1}, {'a..b': []}, {'a..b': 1}, {'.a': []}, {'.a': 1}, {'a.': []}, {'a.': 1}, {'$a': []}, {'$a': 1}, {'$ref': []}, {'$ref': 1}, {'$id': []}, {'$id': 1}, {'$db': []}, {'$db': 1}, {'$sortKey': []}, {'$sortKey': 1}, {'$recordId': []}, {'$recordId': 1}, {'$searchScore': []}, {'$searchScore': 1}, {'$searchSortValues': []}, {'$searchSortValues': 1}, {'$foo': []}, {'$foo': 1}, {'雪': []}, {'雪': 1}, {'a\nb': []}, {'a\nb': 1}, {'a': [{'$unknown': {}}], 'b': 1}, {'b': 1, 'a': [{'$unknown': {}}]}, {'a': [{'$unknown': {}}], '$bad': []}, {'$bad': [], 'a': [{'$unknown': {}}]}, {'a': [{'$limit': 0}], 'b': 1}, {'b': 1, 'a': [{'$limit': 0}]}, {'a': [{'$limit': 0}], '$bad': []}, {'$bad': [], 'a': [{'$limit': 0}]}, {'a': [{'$project': {'x': {'$divide': [1, 0]}}}], 'b': 1}, {'b': 1, 'a': [{'$project': {'x': {'$divide': [1, 0]}}}]}, {'a': [{'$project': {'x': {'$divide': [1, 0]}}}], '$bad': []}, {'$bad': [], 'a': [{'$project': {'x': {'$divide': [1, 0]}}}]}, {'a': [{'$facet': {}}], 'b': 1}, {'b': 1, 'a': [{'$facet': {}}]}, {'a': [{'$facet': {}}], '$bad': []}, {'$bad': [], 'a': [{'$facet': {}}]}, {'a': [{'$out': 'copy'}], 'b': 1}, {'b': 1, 'a': [{'$out': 'copy'}]}, {'a': [{'$out': 'copy'}], '$bad': []}, {'$bad': [], 'a': [{'$out': 'copy'}]}, {'a': [{'$documents': [{'x': 1}]}], 'b': 1}, {'b': 1, 'a': [{'$documents': [{'x': 1}]}]}, {'a': [{'$documents': [{'x': 1}]}], '$bad': []}, {'$bad': [], 'a': [{'$documents': [{'x': 1}]}]}, {'a': [{'$facet': {'out': []}}, {'$unknown': {}}]}, {'a': [{'$unknown': {}}, {'$facet': {'out': []}}]}, {'a': [{'$out': 'copy'}, {'$limit': 0}]}, {'a': [{'$limit': 0}, {'$out': 'copy'}]}, {'a': [{'$documents': [{'x': 1}]}, {'$limit': 0}]}, {'a': [{'$limit': 0}, {'$documents': [{'x': 1}]}]}, {'a': [{'$facet': {'out': []}}], 'b': [{'$unknown': {}}]}, {'a': [{'$unknown': {}}], 'b': [{'$facet': {'out': []}}]}]


def capture(address,client,rows=None):
    if rows is None:rows=[]
    operands=specifications()
    with client(address) as connection:
        db=connection.facet_validation_probe;connection.drop_database(db.name);db.create_collection('empty')
        db.rows.insert_many([{'_id':i,'v':v,'items':[i,i+1]} for i,v in enumerate([0,1,4,5,7,9])])
        db.mixed.insert_many([{'_id':i,'v':v} for i,v in enumerate([-1,0,1,9,10,11,None,'x'])]+[{'_id':99}])
        db.foreign.insert_many([{'_id':i,'v':i} for i in range(12)])
        for collection,index,first in product(['empty','rows'],range(len(operands)),[0,101]):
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


def facet_validation_cases(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
