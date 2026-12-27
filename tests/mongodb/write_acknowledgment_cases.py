"""Acknowledgment controls response serialization without changing execution order."""
from itertools import product
from bson import BSON,Decimal128
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command,canonical

def observe(rows,reference):pass

def write_acknowledgment(addresses,client):
 expected=None;codec=CodecOptions(document_class=RawBSONDocument)
 concerns=[{}, {'w':1},{'w':0},{'w':0,'j':True},{'w':0,'fsync':True},{'w':0,'j':False},{'w':0.9},{'w':Decimal128('0.4')},{'w':'majority'}]
 for address in reversed(addresses):
  captures=[];actual=[];labels=[]
  with client(address) as connection:
   db=connection.write_acknowledgment
   for kind,ordered,concern_index,action in product(['update','delete'],[False,True],range(len(concerns)),range(10)):
    connection.drop_database(db.name);rows=db.rows
    rows.insert_many([{'_id':1,'n':1},{'_id':2,'n':2},{'_id':100,'n':100},{'_id':101,'n':101}]);rows.create_index('n',name='unique_n',unique=True)
    if kind=='update':
     statement={'q':{'_id':1},'u':{'$inc':{'n':10}}}
     changes=[{'u':{'$unknown':{'n':1}}},{'u':[{'$unknown':{'n':1}}]},{'u':[None]},{'u':[{'$set':{'out':{'$divide':[1,0]}}}]},{'multi':True,'sort':{}},{'hint':'absent'},{'arrayFilters':[{'x':1}]},{'u':{'$set':{'n':2}}},{'q':{'_id':9},'u':{'$set':{'n':9}},'upsert':True},{}]
     statement.update(changes[action]);command={'update':'rows','ordered':ordered,'writeConcern':concerns[concern_index],'updates':[{'q':{'_id':100},'u':{'$set':{'visited':True}}},statement,{'q':{'_id':101},'u':{'$set':{'visited':True}}}]}
    else:
     statement={'q':{'_id':1},'limit':1}
     changes=[{'q':{'$unknown':1}},{'q':{'$expr':{'$divide':[1,0]}}},{'q':None},{'q':{'$expr':{'$divide':['$n',0]}}},{'limit':0},{'hint':'absent'},{'collation':{'locale':7}},{'hint':{'$natural':0}},{'q':{'_id':9}},{}]
     statement.update(changes[action]);command={'delete':'rows','ordered':ordered,'writeConcern':concerns[concern_index],'deletes':[{'q':{'_id':100},'limit':1},statement,{'q':{'_id':101},'limit':1}]}
    reply=raw_command(address,db.name,command);stored=[row.raw.hex() for row in rows.with_options(codec_options=codec).find().sort('_id',1)]
    label=[kind,ordered,concern_index,action];captures.append({'case':label,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'rows':stored,'collections':sorted(db.list_collection_names())});actual.append([canonical(reply),stored]);labels.append(label)
   connection.drop_database(db.name)
  observe(captures,expected is None);compare(actual,expected,labels);expected=actual
 return len(actual)
