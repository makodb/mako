"""Distinct path traversal, command ordering, and BSON response limits."""
from itertools import product
from bson import BSON, Binary, Decimal128, Int64
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from distinct_cases import reply
import hashlib

def observe(rows, reference): pass

def distinct_paths(addresses,client):
    documents=[
        {'_id':0,'a':[{'0':'object-zero','01':'object-leading','b':[1,2]},[{'b':3}],{'b':[]}],'a.b':8},
        {'_id':1,'a':{'0':{'b':4},'01':5,'-1':6}},
        {'_id':2,'a':[[[{'b':[7]}]]]},
        {'_id':3,'a':{'$ref':9,'$id':10,'$db':11}},
    ]
    keys=['a','a.b','a.0','a.0.b','a.00','a.01','a.1','a.1.b','a.-1','a.2.b',
          'a.0.0.b','a.0.0.0.b','a.2147483648','a.99999999999999999999999999',
          'a.$ref','a.$id','a.$db','a.$sortKey','a.$recordId','a.$searchScore','a.$searchSortValues']
    expected=None
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.distinct_paths;connection.drop_database(db.name);db.rows.insert_many(documents)
            actual=[];labels=[]
            for key,query,hint in product(keys,[{}, {'_id':0},{'_id':1},{'_id':2}],[{'$natural':1},{'$natural':-1}]):
                labels.append([key,query,hint]);actual.append(reply(db,{'distinct':'rows','key':key,'query':query,'hint':hint}))
            connection.drop_database(db.name)
            compare(actual,expected,labels);expected=actual
    return len(actual)

def distinct_validation(addresses,client):
    errors=[{'key':None},{'key':1},{'key':''},{'query':1},{'query':{'$bad':1}},
            {'hint':None},{'hint':'absent'},{'collation':1},{'collation':{'locale':7}},
            {'readConcern':None},{'maxTimeMS':-1},{'writeConcern':{}},{'let':{}},
            {'querySettings':{}},{'mirrored':None}]
    commands=[]
    for collection,first,second in product(['rows','missing'],range(len(errors)),range(len(errors))):
        if first==second:continue
        commands.append(([collection,first,second],{'distinct':collection,'key':'a',**errors[first],**errors[second]}))
    for collection,help_value,strict in product(['rows','missing',None,''],[False,True,0,1,1.5,'x',None,{},[]],[None,False,True]):
        command={'distinct':collection,'help':help_value}
        if strict is not None:command.update(apiVersion='1',apiStrict=strict)
        commands.append((['help',collection,help_value,strict],command))
    expected=None
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.distinct_validation;connection.drop_database(db.name);db.rows.insert_one({'_id':1,'a':2})
            actual=[reply(db,command) for _,command in commands]
            connection.drop_database(db.name)
            observe([{'case':label,'command':BSON.encode(command).hex(),'reply':response}
                     for (label,command),response in zip(commands,actual)],expected is None)
            compare(actual,expected,[label for label,_ in commands]);expected=actual
    return len(actual)

def distinct_response_limits(addresses,client):
    limit=16*1024*1024-4096
    expected=None
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.distinct_limits;connection.drop_database(db.name);actual=[];labels=[]
            for field,delta in product(['a','x'*100],[-127,-126,-108,-107,-48,-47,-46,-45,-30,-29,-28,-27,-26,-25,-9,-8]):
                db.rows.drop();db.rows.insert_one({'_id':1,field:'x'*(limit+delta)})
                response=db.command({'distinct':'rows','key':field},check=False,codec_options=CodecOptions(document_class=RawBSONDocument))
                outcome=hashlib.sha256(response.raw).hexdigest() if response['ok'] else dict(response)
                labels.append([len(field),delta]);actual.append(outcome)
            connection.drop_database(db.name)
            compare(actual,expected,labels);expected=actual
    return len(actual)
