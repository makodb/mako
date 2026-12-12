"""Random update samples, per-document atomicity and argument diagnostics."""
from itertools import product
from bson import BSON, ObjectId, Int64
from bson.datetime_ms import DatetimeMS
from bson.codec_options import CodecOptions, DatetimeConversion
from bson.raw_bson import RawBSONDocument
from bulk_write_cases import raw_command, canonical

def capture(address,client,rows=None):
    if rows is None:rows=[]
    operands=[{},[],None,True,False,0,1,1.5,'', 'field', [1], [None], {'a':1}, {'$literal':{}}, {'$rand':{}}, {'$divide':[1,0]}]
    with client(address) as connection:
        db=connection.random_update_probe;connection.drop_database(db.name)
        codec=CodecOptions(document_class=RawBSONDocument)
        for operator,index,multi,upsert,ordered in product(['$rand'],range(16),[False,True],[False,True],[False,True]):
            db.samples.delete_many({});db.empty.delete_many({})
            documents=[{'_id':f'{i:04d}','v':value,'tz':'America/New_York','flag':True,'unit':'day','week':'mon'} for i,value in enumerate([DatetimeMS(1580473800123),DatetimeMS(-1),DatetimeMS(2**63-1),None,True])]+[{'_id':'0005'}]
            db.samples.insert_many(documents)
            operand=operands[index];expression={operator:operand}
            pipeline=[{'$set':{'before':True}},{'$set':{'r':expression}}]
            row={'case':[operator,index,multi,upsert,ordered],'requests':[],'replies':[],'trace':[]};rows.append(row)
            for collection,query,options in [('samples',{}, {'multi':multi}),('empty',{'_id':'9000'},{'upsert':upsert})]:
                command={'update':collection,'updates':[{'q':query,'u':pipeline,**options}],'ordered':ordered}
                row['requests'].append(BSON.encode(command).hex())
                reply=raw_command(address,db.name,command);row['replies'].append(reply.raw.hex())
                row['trace'].append(reply.raw.hex())
                row['trace'].append([d.raw.hex() for d in db[collection].with_options(codec_options=codec).find({}).sort('_id')])
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    import math
    normalized_rows=[]
    for row in rows:
        trace=[]
        for entry in row['trace']:
            if isinstance(entry,str):
                trace.append(canonical(RawBSONDocument(bytes.fromhex(entry))))
                continue
            documents=[];samples=[]
            for raw in entry:
                doc=BSON(bytes.fromhex(raw)).decode(CodecOptions(datetime_conversion=DatetimeConversion.DATETIME_AUTO))
                if 'r' in doc:
                    sample=doc['r']
                    assert type(sample) is float and math.isfinite(sample) and 0<=sample<1,('invalid sample',row['case'],sample)
                    samples.append(sample);doc['r']='<random-double>'
                documents.append(BSON.encode(doc).hex())
            if len(samples)>1:
                assert len(set(samples))>1,('random result reused across updated documents',row['case'])
            trace.append(documents)
        normalized_rows.append(trace)
    return normalized_rows
def observe(rows,reference):pass

def random_updates(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
