"""Nested find typing, metadata isolation, help precedence and command echo."""
from itertools import product
from bson import Binary, Decimal128, Int64, Timestamp

def cases():
    values=[None,False,True,0,1,Int64(1),1.5,Decimal128('1.5'),'x',[],{},Binary(b'x'),Timestamp(1,1)]
    for field,value,help_requested in product(['find','filter','projection','sort','hint','skip','limit',
            'batchSize','singleBatch','let','collation','maxTimeMS','help','readConcern','writeConcern',
            'apiVersion','apiStrict','apiDeprecationErrors','$db','unknown','comment','lsid','txnNumber'],values,[False,True]):
        yield ['type',field,repr(value),help_requested],{'explain':{'find':'rows',field:value},'help':help_requested,'verbosity':'queryPlanner'}
    bad=[('filter',1),('unknown',1),('readConcern','x'),('writeConcern','x'),('lsid',{}),
         ('apiVersion','2'),('apiStrict',True),('$db','other'),('maxTimeMS',-1)]
    for first,second,help_requested in product(bad,bad,[False,True]):
        if first[0]==second[0]:continue
        yield ['precedence',first[0],second[0],help_requested],{'explain':dict([('find','rows'),first,second]),'help':help_requested,'verbosity':'queryPlanner'}
    for inside,outside in product([{}, {'apiVersion':'1','apiStrict':True}, {'apiVersion':'2'},
            {'apiVersion':'1','apiStrict':False},{'lsid':{'id':Binary(bytes([241])*16,4)}},
            {'comment':'nested'},{'readConcern':{'level':'snapshot'}}],[{}, {'apiVersion':'1','apiStrict':True},
            {'comment':'outer'},{'readConcern':{'level':'majority'}}]):
        yield ['inheritance',repr(inside),repr(outside)],{'explain':{'find':'rows',**inside},'verbosity':'queryPlanner',**outside}


def observe(rows, reference): pass


def explain_nested_find(addresses, client):
    from bson import BSON
    from bulk_write_cases import raw_command
    matrix=list(cases());expected=None
    for address in reversed(addresses):
        rows=[]
        with client(address) as connection:
            connection.drop_database('explain_probe');db=connection.explain_probe
            db.create_collection('empty')
            db.rows.insert_many([{'_id':i,'a':i%3,'b':i} for i in range(9)])
            db.rows.create_index([('a',1)],name='a_1')
            before=[BSON.encode(row).hex() for row in db.rows.find({}).sort('_id')]
            try:
                for case,command in matrix:
                    row={'case':case,'command':BSON.encode(command).hex()};rows.append(row)
                    reply=raw_command(address,db.name,command);row['reply']=reply.raw.hex()
                    value=BSON(reply.raw).decode()
                    if value.get('ok') and 'queryPlanner' in value:
                        assert 'executionStats' not in value
                        value={key:value for key,value in value.items() if key in ['ok','command']}
                    row['normalized']=BSON.encode(value).hex()
            finally:observe(rows,expected is None)
            actual=[row['normalized'] for row in rows]
            after=[BSON.encode(row).hex() for row in db.rows.find({}).sort('_id')]
            assert before==after and sorted(db.list_collection_names())==['empty','rows']
            if expected is not None:
                differences=[(matrix[i][0],a,b) for i,(a,b) in enumerate(zip(actual,expected,strict=True)) if a!=b]
                assert not differences,differences[:15]
            expected=actual;connection.drop_database(db.name)
    return len(matrix)
