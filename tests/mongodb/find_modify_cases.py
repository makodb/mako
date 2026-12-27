"""FindAndModify raw replies, selected images and durable side effects."""
from itertools import product
from bson import BSON, Binary, Decimal128, Int64, Regex
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare

def find_modify_commands(addresses,client):
    expected=None
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.find_modify_probe;actual=[];labels=[]
            codec=CodecOptions(document_class=RawBSONDocument)
            def capture(label,command,present=True):
                connection.drop_database(db.name)
                if present:db.rows.insert_many([{'_id':1,'a':[1,2],'n':Int64(1)},{'_id':2,'a':[3,4],'n':2}])
                result=db.command(command,check=False,codec_options=codec)
                rows=list(db.rows.with_options(codec_options=codec).find().sort('_id',1))
                labels.append(label)
                actual.append([result.raw.hex(),[row.raw.hex() for row in rows],sorted(db.list_collection_names())])
            base={'findAndModify':'rows','query':{'_id':1},'update':{'$inc':{'n':1}}}
            for present,new,upsert,match in product([False,True],[False,True],[False,True],[False,True]):
             capture(['update',present,new,upsert,match],{**base,'query':{'_id':1 if match else 3},'new':new,'upsert':upsert},present)
            for present,match in product([False,True],[False,True]):
             capture(['remove',present,match],{'findAndModify':'rows','query':{'_id':1 if match else 3},'remove':True},present)
            for update in [{},{'n':7},{'$set':{'n':7}},{'$set':{'a.$':9}},[{'$set':{'n':{'$add':['$n',1]}}}],[],{'$bad':{'n':1}},None,1,'x',[1]]:
             for new in [False,True]:capture(['update_form',BSON.encode({'u':update}).hex(),new],{**base,'query':{'_id':1,'a':2},'update':update,'new':new})
            options={
             'query':[None,0,False,[],{}, {'$bad':1}],
             'sort':[None,0,False,[],{}, {'n':1},{'n':-1},{'n':0}],
             'fields':[None,0,False,[],{}, {'_id':0,'n':1},{'n':{'$add':['$n',1]}},{'a':{'$slice':1}},{'a.$':1}],
             'remove':[None,False,True,0,1,'x',[],{}],
             'new':[None,False,True,0,1,'x',[],{}],
             'upsert':[None,False,True,0,1,'x',[],{}],
             'bypassDocumentValidation':[None,False,True,0,1,'x',[],{}],
             'arrayFilters':[None,0,False,[],{},[None],[0],[{'i':1}]],
             'hint':[None,0,False,[],{},'_id_','absent',{'_id':1},{'$natural':1},{'$natural':-1}],
             'collation':[None,0,False,[],{}, {'locale':'simple'},{'locale':'simple','strength':1}],
             'let':[None,0,False,[],{}, {'x':1},{'x':'$n'}],
             'readConcern':[None,0,[],{}, {'level':'local'},{'level':'majority'},{'level':'snapshot'}],
             'writeConcern':[None,0,[],{}, {'w':0},{'w':1},{'w':'majority'}],
             'maxTimeMS':[None,0,1.5,-1,'x',float('nan'),float('inf'),Int64(100000)],
             'querySettings':[None,{}, {'indexHints':[]}],
            }
            for present,(field,values) in product([False,True],options.items()):
             for number,value in enumerate(values):capture(['option',present,field,number],{**base,field:value},present)
            for extra in [{},{'remove':False},{'remove':None},{'remove':True},{'remove':True,'new':True},{'remove':True,'upsert':True},{'remove':True,'arrayFilters':[]},{'remove':True,'arrayFilters':None}]:
             capture(['combination',BSON.encode(extra).hex()],{'findAndModify':'rows',**extra})
            for name in ['findAndModify','findandmodify']:
             for strict in [False,True]:capture(['api',name,strict],{name:'rows','query':{'_id':1},'update':{},'apiVersion':'1','apiStrict':strict})
             for help_value in [True,False,1,'x',None]:capture(['help',name,help_value],{name:'rows','help':help_value})
            for spec in [0,None,'','a.b','a$b','.x',Binary(bytes(16),4),Binary(b'x')]:capture(['target',BSON.encode({'v':spec}).hex()],{**base,'findAndModify':spec})

            connection.drop_database(db.name)
            compare(actual,expected,labels);expected=actual
    return len(actual)

def find_modify_phases(addresses,client):
    expected=None
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.find_modify_phases;actual=[];labels=[]
            codec=CodecOptions(document_class=RawBSONDocument)
            def capture(label,command,state='populated',unique=False):
                connection.drop_database(db.name)
                if state=='populated':db.rows.insert_many([{'_id':1,'a':[1,2],'n':1},{'_id':2,'a':[3,4],'n':2}])
                if state=='empty':db.create_collection('rows')
                if unique:db.rows.create_index('n',unique=True,name='unique_n')
                result=db.command(command,check=False,codec_options=codec)
                rows=list(db.rows.with_options(codec_options=codec).find().sort('_id',1))
                labels.append(label)
                actual.append([result.raw.hex(),[row.raw.hex() for row in rows],sorted(db.list_collection_names())])
            base={'findAndModify':'rows','query':{'_id':1},'update':{'$set':{'n':0}}}
            projections=[{'out':{'$divide':[1,'$n']}},{'out':{'$divide':[1,0]}},{'a.$':1},{'a':{'$elemMatch':{'$bad':1}}},{'out':{'$slice':['$n',1]}},{'out':{'$cond':[{'$eq':['$n',0]}, {'$divide':[1,'$n']},1]}}]
            for new,number in product([False,True],range(len(projections))):capture(['projection',new,number],{**base,'new':new,'fields':projections[number]})
            for number,fields in enumerate(projections):capture(['remove_projection',number],{'findAndModify':'rows','query':{'_id':1},'remove':True,'fields':fields})
            for new,update in product([False,True],[{'$set':{'n':2}},{'$set':{'_id':2}},[{'$set':{'n':0}},{'$set':{'bad':{'$divide':[1,'$n']}}}]]):capture(['update_failure',new,BSON.encode({'u':update}).hex()],{**base,'new':new,'update':update},unique=True)
            options=[{}, {'query':{'$bad':1}}, {'query':{'$expr':True}}, {'update':{'$bad':{'a':1}}}, {'update':None}, {'fields':{'a':1,'n':0}}, {'sort':{'n':0}}, {'hint':'absent'}, {'let':{'x':'$n'}}, {'arrayFilters':[{'i':1}]}]
            for state,upsert,number in product(['missing','empty','populated'],[False,True],range(len(options))):
             capture(['creation',state,upsert,number],{**base,'query':{'_id':3},'upsert':upsert,**options[number]},state)
            for first,second in [('update','query'),('fields','query'),('sort','update'),('let','update'),('hint','query')]:
             bad={'update':{'$bad':{'a':1}},'query':{'$bad':1},'fields':{'a':1,'n':0},'sort':{'n':0},'let':{'x':'$n'},'hint':'absent'}
             for order in [(first,second),(second,first)]:capture(['order',*order],{**base,order[0]:bad[order[0]],order[1]:bad[order[1]]})

            connection.drop_database(db.name)
            compare(actual,expected,labels);expected=actual
    return len(actual)
