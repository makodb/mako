"""Compare raw BSON distinct replies against MongoDB 8.0, preserving all types."""
from itertools import product
from bson import BSON, Binary, Decimal128, Int64, Regex
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare

def reply(db, command):
    return db.command(command, check=False, codec_options=CodecOptions(document_class=RawBSONDocument)).raw.hex()

def distinct_commands(addresses, client):
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.distinct_probe
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id':1,'a':[1,[1],1,{'b':[2,3]}],'n':Int64(1),'':7},
              {'_id':2,'a':[{'b':4},{'b':[5,None]}],'n':1.0},
              {'_id':3,'a':None,'n':Decimal128('1')},{'_id':4,'a':[],'n':True},
              {'_id':5,'a':{'b':{'c':6}},'n':'1'}, {'_id':6,'n':2}])
            actual=[];labels=[]
            def capture(db, label, command):
                labels.append(label);actual.append(reply(db,command))
            base={'distinct':'rows','key':'a'}
            for key in ['a','a.b','a.b.c','a.0','a.0.b','a.1','n','missing','','.','a.','a..b','$x','a.$x','a\0b']:
                for query in [{},{'_id':{'$lte':3}},{'$expr':{'$gt':['$_id',3]}}]:
                    capture(db,['path',key,query],{**base,'key':key,'query':query})
            options={
              'key':[None,0,True,[],{},Regex('x')],
              'query':[None,0,False,[],{}, {'$bad':1}],
              'hint':[None,0,False,[],{},'absent',{'a':1},{'$natural':1},{'$natural':-1}],
              'collation':[None,0,False,[],{}, {'locale':'simple'}, {'locale':'simple','strength':1}, {'locale':7}],
              'readConcern':[None,0,[],{}, {'level':'local'},{'level':'available'},{'level':'majority'},{'level':'snapshot'},{'level':'linearizable'}],
              'maxTimeMS':[None,0,1.5,-1,'x',float('nan'),float('inf'),Int64(100000)],
              'let':[None,{}, {'x':1}], 'querySettings':[None,{}, {'indexHints':[]}],
              'mirrored':[None,False,1,'x'], 'writeConcern':[None,{}, {'w':1}],
              '$queryOptions':[None,0,{}, {'$readPreference':{'mode':'secondary'}}]}
            for collection,(field,values) in product(['rows','missing'],options.items()):
                for index,value in enumerate(values):capture(db,['option',collection,field,index],{**base,'distinct':collection,field:value})
            for collection in ['rows','missing']:
                capture(db,['missing_key',collection],{'distinct':collection})
                for strict in [False,True]:capture(db,['api',collection,strict],{**base,'distinct':collection,'apiVersion':'1','apiStrict':strict})
            for spec in [0,None,'','a.b','a$b','.x',Binary(bytes(16),4),Binary(b'x')]:
                capture(db,['target',BSON.encode({'v':spec}).hex()],{**base,'distinct':spec})
            db.rows.create_index('n',name='n_value')
            for key,hint,query in product(['a','a.b','n'],[{},'n_value',{'n':1},{'$natural':1}],[{},{'n':{'$gte':1}},{'_id':1}]):
                capture(db,['index',key,hint,query],{**base,'key':key,'query':query,'hint':hint})
            connection.drop_database(db.name)
            compare(actual,expected,labels);expected=actual
    return len(actual)

layouts=[[],[{}],[{'a':None}],[{'a':[]}],[{'a':[None]}],[{}, {'a':None}, {'a':[]}],
 [{'a':Int64(1)}, {'a':1.0}, {'a':Decimal128('1')}],
 [{'a':Decimal128('1')}, {'a':1.0}, {'a':Int64(1)}],
 [{'a':[1.0,Int64(1),Decimal128('1'),2]}],
 [{'a':[[1],[2],None]}], [{'a':[{}, {'b':None},{'b':[1,2]},{'b':[]}]}]]
catalogs=[None,{'key':{'a':1},'name':'candidate'}, {'key':{'a':-1},'name':'candidate'},
 {'key':{'a':1},'name':'candidate','sparse':True}, {'key':{'a.b':1},'name':'candidate'},
 {'key':{'other':1,'a':1},'name':'candidate'}]

def distinct_indexes(addresses,client):
    expected=None
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.distinct_index_probe;actual=[];labels=[]
            for layout,catalog in product(range(len(layouts)),range(len(catalogs))):
                connection.drop_database(db.name);db.create_collection('rows')
                rows=[{'_id':i,**row} for i,row in enumerate(layouts[layout])]
                if rows:db.rows.insert_many(rows)
                spec=catalogs[catalog]
                if spec:db.command({'createIndexes':'rows','indexes':[spec]})
                for key,hint,query in product(['a','a.b'],[None,{'$natural':1},{'$natural':-1},'candidate'],[{}, {'_id':{'$gte':0}},{'a':{'$exists':True}}]):
                    command={'distinct':'rows','key':key,'query':query}
                    if hint is not None:command['hint']=hint
                    labels.append([layout,catalog,key,hint,query]);actual.append(reply(db,command))
            connection.drop_database(db.name)
            compare(actual,expected,labels);expected=actual
    return len(actual)

def distinct_numeric_updates(addresses,client):
    expected=None
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.distinct_type_probe;connection.drop_database(db.name);actual=[];labels=[]
            for array,initial in product([False,True],[1,1.0,Int64(1),Decimal128('1')]):
                db.rows.drop();db.rows.insert_one({'_id':1,'a':[initial] if array else initial});db.rows.create_index('a')
                for replacement in [1.0,Int64(1),Decimal128('1'),1]:
                    update=db.rows.update_one({'_id':1},{'$set':{'a':[replacement] if array else replacement}})
                    replies=[reply(db,{'distinct':'rows','key':'a',**({'hint':{'$natural':1}} if natural else {})}) for natural in [False,True]]
                    labels.append([array,type(initial).__name__,type(replacement).__name__]);actual.append([update.modified_count,replies])
            connection.drop_database(db.name)
            compare(actual,expected,labels);expected=actual
    return len(actual)
