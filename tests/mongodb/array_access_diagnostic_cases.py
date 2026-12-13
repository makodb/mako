"""Array-access diagnostics for typed operands, nullish values and error precedence."""
from itertools import product
from datetime import datetime, timezone
from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from bulk_write_cases import raw_command

MISSING=object()
VALUES=[None,True,4,Int64(4),2.5,Decimal128('4'),'x',{},[],[1,None,3],Binary(b'a'),
        ObjectId('012345678901234567890123'),Timestamp(1,2),datetime(2020,1,1,tzinfo=timezone.utc),
        Regex('a'),Code('return 1'),Code('return x',{'x':1}),MinKey(),MaxKey(),MISSING]
INDICES=[None,True,0,Int64(2),1.0,0.5,Decimal128('1'),Decimal128('1.5'),'x',{},[],
         float('nan'),float('inf'),Int64(2147483648),Int64(-2147483649),MISSING]


def scenarios():
    for operator in ['$arrayElemAt','$first','$last']:
        for vi,ii,literal,aggregate in product(range(len(VALUES)),range(len(INDICES)) if operator=='$arrayElemAt' else [0],range(2),range(2)):
            yield operator,vi,ii,literal,aggregate


def definition(case):
    operator,vi,ii,literal,aggregate=case
    value=VALUES[vi];index=INDICES[ii];document={'_id':1}
    if value is not MISSING:document['v']=value
    if index is not MISSING:document['idx']=index
    left=({'$literal':value} if value is not MISSING else '$missing') if literal else '$v'
    right=({'$literal':index} if index is not MISSING else '$missing') if literal else '$idx'
    expression={operator:[left,right] if operator=='$arrayElemAt' else left}
    projection={'_id':1,'out':expression}
    command=({'aggregate':'rows','pipeline':[{'$project':projection}],'cursor':{'batchSize':1000}}
             if aggregate else {'find':'rows','projection':projection,'batchSize':1000})
    update={'update':'rows','updates':[{'q':{'_id':1},'u':document,'upsert':True}]}
    return update,command


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.array_access_diagnostic_probe
        connection.drop_database(db.name)
        created=raw_command(address,db.name,{'create':'rows'});assert created['ok']==1
        for case in scenarios():
            update,command=definition(case)
            setup=raw_command(address,db.name,update);assert setup['ok']==1
            rows.append({'case':list(case),'setup_command':BSON.encode(update).hex(),'setup':setup.raw.hex(),
                         'command':BSON.encode(command).hex(),'reply':raw_command(address,db.name,command).raw.hex()})
        connection.drop_database(db.name)
    return rows


def normalized(raw):
    from bson.raw_bson import RawBSONDocument
    from bulk_write_cases import canonical
    return canonical(RawBSONDocument(bytes.fromhex(raw)))


def array_access_diagnostics(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client)
        actual=[normalized(row['reply']) for row in rows]
        if expected is not None:
            differences=[{'case':row['case'],'actual':a,'expected':e} for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:8])
        expected=actual
    return len(expected)
