"""Compare the selected document, returned image and stored state across plans."""
from itertools import product
from decimal import Decimal
from bson import BSON, Decimal128, Int64
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare

layouts=[
    [{'_id':2,'a':2,'n':0},{'_id':1,'a':1,'n':0},{'_id':3,'a':3,'n':0},{'_id':4,'n':0}],
    [{'_id':2,'a':[2,4],'n':0},{'_id':1,'a':[1,3],'n':0},{'_id':3,'a':[],'n':0},{'_id':4,'a':None,'n':0}],
    [{'_id':2,'a':Int64(1),'n':2},{'_id':1,'a':1.0,'n':1},{'_id':3,'a':Decimal128('1'),'n':0},{'_id':4,'a':2,'n':3}],
]
catalogs=[None,{'a':1},{'a':-1},{'a':1,'n':1}]
queries=[{}, {'_id':1}, {'_id':{'$eq':1}}, {'a':1}, {'a':{'$gte':1,'$lt':3}}, {'a':None}]
sorts=[None,{'a':1},{'a':-1},{'_id':-1}]
hints=[None,'candidate',{'$natural':-1}]
fields=[{}, {'_id':0,'picked':'$_id','n':1}]

def observe(raw,allowed,cases,reference):
    """Artifact runners replace this hook to retain every unnormalized BSON reply."""

def sort_key(document,spec):
    # This oracle covers only these numeric/null/empty-array fixtures. It does
    # not assume a storage order or a stable ordering among equal sort keys.
    field,direction=next(iter(spec.items()))
    value=document.get(field)
    if isinstance(value,list):
        if not value:return (0,Decimal(0))
        value=min(value) if direction==1 else max(value)
    if value is None:return (1,Decimal(0))
    if isinstance(value,Decimal128):value=value.to_decimal()
    return (2,Decimal(value))

def find_modify_selection(addresses,client):
    expected=None;allowed={};matches={}
    cases=list(product(range(len(layouts)),range(len(catalogs)),['before','after','remove'],
        range(len(queries)),range(len(sorts)),range(len(hints)),range(len(fields))))
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.find_modify_selection;actual=[];raw=[]
            codec=CodecOptions(document_class=RawBSONDocument)
            for layout,catalog,mode,query,sort,hint,projection in cases:
                connection.drop_database(db.name)
                db.rows.insert_many(layouts[layout])
                if catalogs[catalog]:db.command({'createIndexes':'rows','indexes':[{'key':catalogs[catalog],'name':'candidate'}]})
                command={'findAndModify':'rows','query':queries[query],'fields':fields[projection]}
                if mode=='remove':command['remove']=True
                else:command.update({'update':{'$inc':{'n':1}},'new':mode=='after'})
                if sorts[sort] is not None:command['sort']=sorts[sort]
                if hints[hint] is not None:command['hint']=hints[hint]
                oracle_key=(layout,mode,query,sort,projection)
                if expected is None and oracle_key not in allowed:
                    candidates=list(db.rows.find(queries[query]))
                    if sorts[sort] and candidates:
                        direction=next(iter(sorts[sort].values()))
                        key=(min if direction==1 else max)(sort_key(row,sorts[sort]) for row in candidates)
                        candidates=[row for row in candidates if sort_key(row,sorts[sort])==key]
                    matches[oracle_key]=[row['_id'] for row in candidates]
                    allowed[oracle_key]={}
                    # Obtain each legal image and write from the reference with
                    # selection constrained to that row. Restore the fixture
                    # after each command so these are independent outcomes.
                    for row in candidates:
                        forced={k:v for k,v in command.items() if k not in ('hint','sort')}
                        forced['query']={'$and':[queries[query],{'_id':row['_id']}]}
                        reply=db.command(forced,codec_options=codec)
                        after=list(db.rows.with_options(codec_options=codec).find().sort('_id',1))
                        allowed[oracle_key][row['_id']]=[reply.raw.hex(),[r.raw.hex() for r in after]]
                        db.rows.delete_many({});db.rows.insert_many(layouts[layout])
                    if not candidates:
                        forced={k:v for k,v in command.items() if k not in ('hint','sort')}
                        reply=db.command(forced,codec_options=codec)
                        after=list(db.rows.with_options(codec_options=codec).find().sort('_id',1))
                        allowed[oracle_key][None]=[reply.raw.hex(),[r.raw.hex() for r in after]]
                # An explicit natural hint without a sort must agree with this
                # engine's own physical order, even though engines may differ.
                natural_id=None
                if hints[hint]=={'$natural':-1} and sorts[sort] is None:
                    natural=list(db.rows.find(queries[query]).hint({'$natural':-1}).limit(1))
                    if natural:natural_id=natural[0]['_id']
                result=db.command(command,check=False,codec_options=codec)
                rows=list(db.rows.with_options(codec_options=codec).find().sort('_id',1))
                observation=[result.raw.hex(),[row.raw.hex() for row in rows]]
                raw.append(observation)
                if result.get('ok'):
                    choices=allowed[oracle_key]
                    if hints[hint]=={'$natural':-1} and sorts[sort] is None:
                        choices={natural_id:choices.get(natural_id)}
                    valid=observation in choices.values()
                    actual.append(['legal-outcome'] if valid else ['invalid-outcome',observation,matches[oracle_key]])
                else:actual.append(observation)
            connection.drop_database(db.name)
            observe(raw,[[list(key),list(values.items())] for key,values in allowed.items()],cases,expected is None)
            if expected is None:
                assert all(row[0]!='invalid-outcome' for row in actual), 'reference violated the legal-outcome oracle'
            compare(actual,expected,cases);expected=actual
    return len(cases)
