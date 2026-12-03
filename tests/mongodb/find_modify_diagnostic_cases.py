"""Projection phases, cross-command diagnostics and typed unique key failures."""
from itertools import product
from bson import BSON, Int64, Decimal128
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare as compare_values

def compare(actual,expected,labels):
    def canonical(rows):
        if rows is None:return None
        result=[]
        for label,row in zip(labels,rows):
            if label[:2]==['shared','update']:
                # Command envelope field order is not a BSON document value.
                # Keep nested write errors and stored documents byte-exact.
                reply=RawBSONDocument(bytes.fromhex(row[0]))
                row=[BSON.encode({key:reply[key] for key in sorted(reply)}).hex(),*row[1:]]
            result.append(row)
        return result
    compare_values(canonical(actual),canonical(expected),labels)

def find_modify_diagnostics(addresses,client):
    expected=None
    for address in reversed(addresses):
        with client(address) as connection:
         db=connection.find_modify_diagnostics;actual=[];labels=[]
         codec=CodecOptions(document_class=RawBSONDocument)
         def capture(label,command,state='populated',documents=None,index=None):
          connection.drop_database(db.name)
          if state=='populated':db.rows.insert_many(documents or [{'_id':1,'a':[1,2],'n':1},{'_id':2,'a':[3,4],'n':2}])
          if state=='empty':db.create_collection('rows')
          if index:db.command({'createIndexes':'rows','indexes':[{'key':index,'unique':True,'name':'unique_key'}]})
          reply=db.command(command,check=False,codec_options=codec)
          rows=list(db.rows.with_options(codec_options=codec).find().sort('_id',1))
          labels.append(label)
          actual.append([reply.raw.hex(),[r.raw.hex() for r in rows],sorted(db.list_collection_names())])
         projections=[{'a':1,'n':0},{'x':{'$divide':[1,0]}},{'a.$':1},{'x':{'$bad':1}}]
         queries=[{'_id':1},{'_id':{'$eq':1}},{'n':1},{}]
         for state,remove,query,projection in product(['missing','empty','populated'],[False,True],range(4),range(4)):
          command={'findAndModify':'rows','query':queries[query],'fields':projections[projection]}
          command.update({'remove':True} if remove else {'update':{'$inc':{'n':1}}})
          capture(['projection',state,remove,query,projection],command,state)
         for command_name,kind in product(['findAndModify','update','find','aggregate'],range(7)):
          update=[{'$bad':{'n':1}},{'$inc':{'n':1}},{'$set':{'_id':3}},{'_id':3,'n':7},[{'$set':{'_id':3}}],{'$unset':{'_id':1}},{'$inc':{'n':1}}][kind]
          extra={'arrayFilters':[{'i':1}]} if kind==1 else {}
          if command_name=='findAndModify':command={'findAndModify':'rows','query':{'_id':1},'update':update,**extra}
          elif command_name=='update':command={'update':'rows','updates':[{'q':{'_id':1},'u':update,**extra}]}
          elif command_name=='find':command={'find':'rows','filter':{'_id':1},'projection':{'a.$':1} if kind%2 else {'x':{'$slice':['$n',1]}}}
          else:command={'aggregate':'rows','pipeline':[{'$project':{'x':{'$slice':['$n',1]}}}],'cursor':{}}
          if kind==6:command['let']={'x':'$n'}
          capture(['shared',command_name,kind],command)
         for existing,incoming,pattern in product([2,Int64(2),2.0,Decimal128('2')],[2,Int64(2),2.0,Decimal128('2')],[{'n':1},{'n':-1,'a':1}]):
          docs=[{'_id':1,'n':1,'a':0},{'_id':2,'n':existing,'a':0}]
          capture(['duplicate',BSON.encode({'e':existing,'i':incoming,'p':pattern}).hex()],{'findAndModify':'rows','query':{'_id':1},'update':{'$set':{'n':incoming}}},documents=docs,index=pattern)
         connection.drop_database(db.name)
         compare(actual,expected,labels);expected=actual
    return len(actual)

def find_modify_field_order(addresses,client):
    expected=None
    pairs=[('update','query'),('fields','query'),('sort','update'),('let','update'),('hint','query')]
    bad={'update':{'$bad':{'a':1}},'query':{'$bad':1},'fields':{'a':1,'n':0},
         'sort':{'n':0},'let':{'x':'$n'},'hint':'absent'}
    codec=CodecOptions(document_class=RawBSONDocument)
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.find_modify_field_order;actual=[];labels=[]
            for state,upsert,pair in product(['missing','empty','populated'],[False,True],pairs):
                for order in [pair,pair[::-1]]:
                    connection.drop_database(db.name)
                    if state=='empty':db.create_collection('rows')
                    if state=='populated':db.rows.insert_one({'_id':1,'n':1})
                    base={'findAndModify':'rows','query':{'_id':1},'update':{'$inc':{'n':1}},'upsert':upsert}
                    # Remove existing keys before adding them: dict replacement
                    # alone would retain their earlier BSON field positions.
                    command={key:value for key,value in base.items() if key not in order}
                    command.update((key,bad[key]) for key in order)
                    reply=db.command(command,check=False,codec_options=codec)
                    rows=list(db.rows.with_options(codec_options=codec).find().sort('_id',1))
                    labels.append([state,upsert,*order])
                    actual.append([reply.raw.hex(),[row.raw.hex() for row in rows],sorted(db.list_collection_names())])
            connection.drop_database(db.name)
            compare(actual,expected,labels);expected=actual
    return len(actual)
