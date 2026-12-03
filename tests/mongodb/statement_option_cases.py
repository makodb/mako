"""Standalone write option envelopes, parse phases and command bindings."""
from itertools import product
from bson import BSON,Int64,Decimal128
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command,canonical

def observe(rows,reference):
    """Keep full BSON command/reply/state for provenance."""

def specifications():
    out=[]
    def add(kind,name,patch=None,command=None,remove=()):out.append((kind,name,patch or {},command or {},remove))
    hints=[None,{},'n_1','absent',{'n':-1},{'$natural':1},{'$natural':-1},{'$natural':0},{'$natural':'bad'},7,True,[],{'_id':-1},{'n':1,'_id':1}]
    collations=[None,{},{'locale':'simple'},{'locale':'simple','caseLevel':False},{'locale':7},{'strength':1},[]]
    for kind in ['update','delete']:
        for field,values in [('hint',hints),('collation',collations),('q',[None,[],1,{'$unknown':1}])]:
            for i,value in enumerate(values):add(kind,[field,i],{field:value})
        add(kind,'missing_q',remove=('q',));add(kind,'unknown_field',{'unrecognized':True})
        for i,variables in enumerate([None,{}, {'v':2},{'bad-name':1},{'v':'$n'},{'NOW':1},[]]):
            add(kind,['command_let',i],{'q':{'$expr':{'$eq':['$n','$$v']}}},{'let':variables})
    for field,values in [
        ('sort',[None,{}, {'n':1},{'n':-1},{'$natural':1},{'n':0},{'n':'bad'},['n'],1]),
        ('c',[None,{}, {'v':7},[]]),
        ('multi',[None,True,0,1,[]]),('upsert',[None,True,0,1,[]]),
        ('u',[None,42,[],[None],['x']]),('arrayFilters',[None,[],[None],[1],[{'x':0}]])]:
        for i,value in enumerate(values):add('update',[field,i],{field:value})
    add('update','missing_u',remove=('u',))
    for i,sort in enumerate([None,{}, {'n':-1},{'$natural':-1}]):add('update',['multi_sort',i],{'multi':True,'sort':sort})
    for i,constants in enumerate([None,{}, {'v':7}, {'ROOT':1}, {'Bad':1}]):
        add('update',['pipeline_constants',i],{'u':[{'$set':{'out':'$$v'}}],'c':constants},{'let':{'v':9}})
    for i,patch in enumerate([
        {'sort':{'n':-1},'hint':'n_1'}, {'sort':{'$natural':-1},'hint':'n_1'},
        {'sort':{'$natural':1},'hint':{'$natural':-1}}, {'sort':{'n':1},'hint':{'$natural':-1}},
        {'u':[{'$set':{'out':1}}],'arrayFilters':[]}, {'hint':'absent','upsert':True},
        {'hint':'absent','q':{'$unknown':1}}, {'hint':'absent','u':{'$unknown':{'n':1}}},
    ]):add('update',['combination',i],patch)
    for i,value in enumerate([None,0,1,2,-1,0.5,True,'0',[],Decimal128('1'),Int64(1)]):add('delete',['limit',i],{'limit':value})
    add('delete','missing_limit',remove=('limit',));add('delete','sort_unknown',{'sort':{'n':1}})
    for kind in ['update','delete']:
        for field,patch in [('hint',{'hint':'n_1'}),('collation',{'collation':{'locale':'simple'}})]:
            add(kind,['api_strict',field],patch,{'apiVersion':'1','apiStrict':True})
    add('update',['api_strict','sort'],{'sort':{'n':1}},{'apiVersion':'1','apiStrict':True})
    return out

def statement_options(addresses,client):
    expected=None;codec=CodecOptions(document_class=RawBSONDocument)
    for address in reversed(addresses):
        captures=[];labels=[];actual=[]
        with client(address) as connection:
            for present,ordered,(kind,name,patch,extra,removed) in product([False,True],[False,True],specifications()):
                connection.drop_database('statement_options');db=connection.statement_options;rows=db.rows
                if present:
                    rows.insert_many([{'_id':1,'n':1},{'_id':2,'n':3},{'_id':100,'tag':'before'},{'_id':101,'tag':'after'}])
                    rows.create_index('n',name='n_1')
                statement={'q':{'n':{'$gte':1}}}
                if kind=='update':statement.update({'u':{'$inc':{'n':1}},'multi':False})
                else:statement['limit']=1
                statement.update(patch)
                if kind == "update" and statement.get("upsert") is True:
                    statement["u"] = {**statement["u"], "$setOnInsert": {"_id": 9}}
                for field in removed:statement.pop(field,None)
                if kind=='update':
                    items=[{'q':{'_id':100},'u':{'$set':{'visited':True}},'upsert':True},statement,{'q':{'_id':101},'u':{'$set':{'visited':True}},'upsert':True}]
                    command={'update':'rows','ordered':ordered,'updates':items,**extra}
                else:
                    items=[{'q':{'_id':100},'limit':1},statement,{'q':{'_id':101},'limit':1}]
                    command={'delete':'rows','ordered':ordered,'deletes':items,**extra}
                reply=raw_command(address,db.name,command)
                stored=[row.raw.hex() for row in rows.with_options(codec_options=codec).find().sort('_id',1)]
                collections=sorted(db.list_collection_names());label=[present,ordered,kind,name]
                captures.append({'case':label,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'rows':stored,'collections':collections})
                labels.append(label);actual.append([canonical(reply),stored,collections])
            connection.drop_database('statement_options')
        observe(captures,expected is None)
        compare(actual,expected,labels);expected=actual
    return len(actual)
