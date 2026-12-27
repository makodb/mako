"""Command bindings shared by update statements, including error side effects."""
from itertools import product
from bson import BSON
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare as compare_values

def compare(actual,expected,labels):
    def canonical(rows):
        if rows is None:return None
        result=[]
        for reply,stored,collections in rows:
            raw=RawBSONDocument(bytes.fromhex(reply))
            result.append([BSON.encode({key:raw[key] for key in sorted(raw)}).hex(),stored,collections])
        return result
    compare_values(canonical(actual),canonical(expected),labels)

def update_command_let(addresses,client):
    bindings=[None,0,[],{}, {'v':2},{'v':{'$add':[1,1]}},{'v':'$n'},
              {'v':{'$divide':[1,0]}},{'Bad':1},{'NOW':1},{'v':'$$unknown'},
              {'v':1,'w':'$$v'},{'v':'$$w','w':1}]
    expected=None
    codec=CodecOptions(document_class=RawBSONDocument)
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.update_command_let;actual=[];labels=[]
            for state,ordered,upsert,expression,binding in product(
                    ['missing','empty','populated'],[False,True],[False,True],[False,True],range(len(bindings))):
                connection.drop_database(db.name)
                if state=='empty':db.create_collection('rows')
                if state=='populated':db.rows.insert_many([{'_id':1,'n':1},{'_id':2,'n':2}])
                query={'$expr':{'$eq':['$n','$$v']}} if expression else {'_id':1}
                command={'update':'rows','ordered':ordered,'let':bindings[binding],'updates':[
                    {'q':query,'u':[{'$set':{'out':'$$v'}}],'upsert':upsert},
                    {'q':{'_id':2},'u':[{'$set':{'out':'$$v'}}],'upsert':upsert}]}
                reply=db.command(command,check=False,codec_options=codec)
                rows=list(db.rows.with_options(codec_options=codec).find().sort('_id',1))
                labels.append([state,ordered,upsert,expression,binding])
                actual.append([reply.raw.hex(),[row.raw.hex() for row in rows],sorted(db.list_collection_names())])
            connection.drop_database(db.name)
            compare(actual,expected,labels);expected=actual
    return len(actual)

def binding_error_contexts(addresses,client):
    expected=None
    codec=CodecOptions(document_class=RawBSONDocument)
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.binding_error_contexts;actual=[];labels=[]
            def capture(label,command):
                connection.drop_database(db.name)
                db.rows.insert_one({'_id':1,'n':1})
                reply=db.command(command,check=False,codec_options=codec)
                rows=list(db.rows.with_options(codec_options=codec).find().sort('_id',1))
                labels.append(label)
                actual.append([reply.raw.hex(),[row.raw.hex() for row in rows],sorted(db.list_collection_names())])
            bases=[{'find':'rows','filter':{'_id':1}},
                   {'aggregate':'rows','pipeline':[],'cursor':{}},
                   {'update':'rows','updates':[{'q':{'_id':1},'u':{'$inc':{'n':1}}}]},
                   {'findAndModify':'rows','query':{'_id':1},'update':{'$inc':{'n':1}}}]
            for name,number in product(['','Bad','1v','_v','a.b','a b','a$','v'],range(4)):
                capture(['name',name,number],{**bases[number],'let':{name:'$n'}})
            for reference,number in product(['$$missing','$$missing.x'],range(4)):
                command=dict(bases[number]);stage={'$project':{'out':reference}}
                if number==0:command['projection']={'out':reference}
                elif number==1:command['pipeline']=[stage]
                elif number==2:command['updates']=[{'q':{'_id':1},'u':[stage]}]
                else:command['update']=[stage]
                capture(['variable',reference,number],command)
            for stage,number in product(['$set','$addFields','$project','$replaceWith','$replaceRoot'],[1,2,3]):
                command=dict(bases[number])
                value='$$missing' if stage=='$replaceWith' else {'newRoot':'$$missing'} if stage=='$replaceRoot' else {'out':'$$missing'}
                pipeline=[{stage:value}]
                if number==1:command['pipeline']=pipeline
                elif number==2:command['updates']=[{'q':{'_id':1},'u':pipeline}]
                else:command['update']=pipeline
                capture(['stage',stage,number],command)
            connection.drop_database(db.name)
            compare(actual,expected,labels);expected=actual
    return len(actual)
