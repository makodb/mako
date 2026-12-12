"""Date difference updates retain per-document atomicity and write diagnostics."""
from itertools import product
from bson import BSON, ObjectId, Int64
from bson.datetime_ms import DatetimeMS
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from bulk_write_cases import raw_command, canonical

def capture(address,client,rows=None):
    if rows is None:rows=[]
    base={'startDate':'$v','endDate':DatetimeMS(1578614400000),'unit':'day'}
    operands=[base,{**base,'unit':'month'},{**base,'unit':'millisecond'},
        {**base,'timezone':'$tz'},{**base,'unit':'week','startOfWeek':'$week'},
        {**base,'startDate':'$missing'},{**base,'startDate':'$$REMOVE'},
        {**base,'startDate':True},{**base,'unit':None},{**base,'endDate':None},
        {**base,'unit':'bad'},{**base,'endDate':{'$size':'$v'}},
        {**base,'timezone':'bad-zone'},
        {**base,'startDate':DatetimeMS(-(2**63)),'endDate':DatetimeMS(2**63-1),'unit':'millisecond'},
        {**base,'endDate':'$missing'},{**base,'startOfWeek':'bad'}]
    with client(address) as connection:
        db=connection.date_diff_update_probe;connection.drop_database(db.name)
        codec=CodecOptions(document_class=RawBSONDocument)
        for operator,index,multi,upsert,ordered in product(['$dateDiff'],range(16),[False,True],[False,True],[False,True]):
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
    return [[canonical(RawBSONDocument(bytes.fromhex(entry))) if isinstance(entry,str) else entry
             for entry in row['trace']] for row in rows]
def observe(rows,reference):pass

def date_diff_updates(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
