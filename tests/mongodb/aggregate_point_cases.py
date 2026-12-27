"""Aggregate cursor exhaustion after canonical identifier equality rewrites."""
from itertools import product

def rewrite_requests():
    point={'_id':1};empty={'_id':{'$in':[]}};false={'$expr':False};true={'$expr':True}
    dead=[empty,false,{'$and':[empty,false]},{'$and':[false,empty]},
          {'$and':[empty,true]},{'$and':[empty,{'a':7}]},{'_id':{'$gt':3,'$lt':1}}]
    predicates=[point,{'_id':{'$eq':1}},{'$and':[point]},{'$or':[point]},
                {'_id':{'$in':[1]}},{'_id':{'$gte':1,'$lte':1}}]
    predicates += [{'$or':parts} for branch in dead for parts in [[branch,point],[point,branch]]]
    tails=[[],[{'$project':{'_id':1}}],[{'$project':{'_id':0,'a':1}}],
           [{'$sort':{'_id':1}}],[{'$sort':{'_id':-1}}],[{'$sort':{'a':1}}],
           [{'$skip':1}],[{'$limit':1}]]
    for (index,predicate),tail,batch,hint in product(enumerate(predicates),tails,[0,1,2],
            [{},{'hint':'_id_'},{'hint':{'$natural':1}}]):
        yield [index,repr(tail),batch,repr(hint)],{'aggregate':'rows','pipeline':[{'$match':predicate},*tail],
            'cursor':{'batchSize':batch},**hint}

def setup_rewrites(db):
    db.rows.insert_one({'_id':1,'a':2})

from datetime import datetime,timezone
from bson import Binary,Code,Decimal128,Int64,MaxKey,MinKey,ObjectId,Timestamp
values=[None,3,Int64(3),3.0,Decimal128('3'),-0.0,float('nan'),float('inf'),-float('inf'),
 '', 'abc', 'a"b', {}, {'x':1},Binary(b'x'),Binary(bytes(16),4),
 ObjectId('000000000000000000000001'),False,datetime(2020,1,1,tzinfo=timezone.utc),
 Timestamp(1,2),Code('x'),Code('x',{'a':1}),MinKey(),MaxKey()]
def value_requests():
 for (index,value),shape,tail,batch,hint in product(enumerate(values),range(4),
  [[],[{'$project':{'_id':1}}],[{'$sort':{'_id':1}}]],[0,1,2],[{}, {'hint':'_id_'},{'hint':{'$natural':1}}]):
  point={'_id':{'$eq':value}}
  predicates=[point,{'$or':[point]},{'_id':{'$in':[value]}},
   {'$or':[{'$and':[{'_id':{'$in':[]}},{'$expr':False}]},point]}]
  yield [index,shape,repr(tail),batch,repr(hint)],{'aggregate':f'c{index}',
   'pipeline':[{'$match':predicates[shape]},*tail],'cursor':{'batchSize':batch},**hint}
def setup_values(db):
 for index,value in enumerate(values):db[f'c{index}'].insert_one({'_id':value,'a':2})


def observe(rows,reference):pass


def check(addresses,client,requests,setup,database):
    from bson import BSON
    from bulk_write_cases import raw_command
    expected=None;cases=list(requests())
    for address in reversed(addresses):
        rows=[]
        with client(address) as connection:
            connection.drop_database(database);db=connection[database];setup(db)
            before={name:[BSON.encode(row).hex() for row in db[name].find()] for name in db.list_collection_names()}
            try:
                for case,command in cases:
                    row={'case':case,'command':BSON.encode(command).hex(),'replies':[],'trace':[]};rows.append(row)
                    current=command
                    for _ in range(8):
                        reply=raw_command(address,db.name,current);row['replies'].append(reply.raw.hex())
                        decoded=BSON(reply.raw).decode()
                        if not decoded['ok']:
                            row['trace'].append(['error',decoded]);break
                        cursor=decoded['cursor'];batch=cursor.get('firstBatch',cursor.get('nextBatch'))
                        row['trace'].append([bool(cursor['id']),cursor['ns'],[BSON.encode(document).hex() for document in batch]])
                        if not cursor['id']:break
                        current={'getMore':cursor['id'],'collection':command['aggregate'],'batchSize':1}
                    else:raise AssertionError(('cursor did not exhaust',case))
            finally:observe(rows,expected is None)
            actual=[row['trace'] for row in rows]
            after={name:[BSON.encode(row).hex() for row in db[name].find()] for name in db.list_collection_names()}
            assert before==after
            if expected is not None:
                differences=[(cases[index][0],left,right) for index,(left,right) in enumerate(zip(actual,expected,strict=True)) if left!=right]
                assert not differences,(len(differences),differences[:12])
            expected=actual;connection.drop_database(db.name)
    return len(cases)


def aggregate_point_rewrites(addresses,client):
    return check(addresses,client,rewrite_requests,setup_rewrites,'aggregate_point_rewrites')


def aggregate_point_values(addresses,client):
    return check(addresses,client,value_requests,setup_values,'aggregate_point_values')
