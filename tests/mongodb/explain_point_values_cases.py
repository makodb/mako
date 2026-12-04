from itertools import product
from datetime import datetime,timezone
from bson import Binary,Code,Decimal128,Int64,MaxKey,MinKey,ObjectId,Timestamp

def requests():
    values=[3,Int64(3),3.0,Decimal128('3'),-0.0,float('nan'),float('inf'),-float('inf'),
        '', 'abc', 'a"b', {}, {'x':1},Binary(b'x'),Binary(bytes(16),4),
        ObjectId('000000000000000000000001'),False,datetime(2020,1,1,tzinfo=timezone.utc),
        Timestamp(1,2),Code('x'),Code('x',{'a':1}),MinKey(),MaxKey()]
    for collection,level,(index,value),projection in product(['missing','empty','rows'],
            ['queryPlanner','executionStats','allPlansExecution'],enumerate(values),[{}, {'projection':{'_id':0,'a':1}}]):
        yield [collection,level,index,repr(projection)],{'explain':{'find':collection,'filter':{'_id':{'$eq':value}},**projection},'verbosity':level}

def setup(db):
    db.create_collection('empty')
    db.rows.insert_many([{'_id':i,'a':i%4} for i in range(11)])


def observe(rows,reference):pass


def explain_point_values(addresses,client):
    from explain_sort_cases import check
    return check(addresses,client,list(requests()),observe,setup)
