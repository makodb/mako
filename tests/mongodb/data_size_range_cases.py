"""Index eligibility, compound prefix bounds and per-range stopping limits."""
from bson import BSON, Decimal128, Int64, MinKey, MaxKey
from aggregate_cases import compare
from bulk_write_cases import raw_command
from data_size_cases import summary,stored
def observe(rows,reference):pass
SCENARIOS=[
 ('no_secondary',[]),('ascending',[{'key':{'n':1},'name':'n_1'}]),
 ('descending',[{'key':{'n':-1},'name':'n_neg'}]),
 ('compound',[{'key':{'n':1,'m':-1},'name':'n_m'}]),
 ('compound_negative',[{'key':{'n':-1,'m':1},'name':'n_neg_m'}]),
 ('hidden',[{'key':{'n':1},'name':'hidden','hidden':True}]),
 ('sparse',[{'key':{'n':1},'name':'sparse','sparse':True}]),
 ('multikey',[{'key':{'n':1},'name':'multi'}]),
 ('was_multikey',[{'key':{'n':1},'name':'was_multi'}]),
 ('compound_multikey_tail',[{'key':{'n':1,'m':1},'name':'n_m_multi'}]),
 ('mixed_candidates',[{'key':{'n':1},'name':'hidden','hidden':True},{'key':{'n':1,'m':1},'name':'ready'}]),
]
def requests(ns):
    patterns=[None,{}, {'n':1},{'n':Int64(1)},{'n':1.0},{'n':Decimal128('1.00')},{'n':-1},{'n':1,'m':-1},{'n':-1,'m':1}]
    bounds=[({'n':1},{'n':4}),({'n':4},{'n':1}),({'n':2},{'n':2}),
        ({'n':1,'m':4},{'n':4,'m':1}),({'n':1},{'n':4,'m':1}),
        ({'n':1,'m':4},{'n':4}),({'n':1},{'m':4}),
        ({'n':MinKey()},{'n':MaxKey()})]
    for pi,pattern in enumerate(patterns):
        for bi,(lower,upper) in enumerate(bounds):
            yield ['bounds',pi,bi],{'dataSize':ns,'min':lower,'max':upper,**({'keyPattern':pattern} if pattern is not None else {})}
    for estimate in [False,True]:
        for lower,upper,pattern in [({'n':1},{'n':4},{'n':1}),({'n':4},{'n':1},{'n':-1})]:
            for limit in [{'maxObjects':1},{'maxObjects':2},{'maxSize':1},{'maxSize':100},{'maxObjects':-1}]:
                yield ['limits',estimate,repr(pattern),limit],{'dataSize':ns,'min':lower,'max':upper,'keyPattern':pattern,'estimate':estimate,**limit}
    yield ['all_estimate_limits'],{'dataSize':ns,'estimate':True,'maxObjects':1,'maxSize':1}

def data_size_ranges(addresses,client):
    expected=None
    for address in reversed(addresses):
        actual,labels,captures=[],[],[]
        with client(address) as connection:
            name='data_size_ranges';connection.drop_database(name);db=connection[name]
            for scenario,specs in SCENARIOS:
                rows=[{'_id':i,'n':i,'m':5-i,'payload':'λ'*(i+1)} for i in range(5)]
                if scenario in ['multikey','was_multikey']:rows[2]['n']=[2,7]
                if scenario=='compound_multikey_tail':rows[2]['m']=[2,7]
                db[scenario].insert_many(rows)
                if specs:db.command({'createIndexes':scenario,'indexes':specs})
                if scenario=='was_multikey':db[scenario].update_one({'_id':2},{'$set':{'n':2}})
                before=stored(db)[scenario]
                for label,command in requests(name+'.'+scenario):
                    reply=raw_command(address,name,command);value=summary(reply)
                    captures.append({'scenario':scenario,'case':label,'database':name,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'summary':value})
                    actual.append(value);labels.append([scenario,label])
                after=stored(db)[scenario];assert after==before
            connection.drop_database(name)
        observe(captures,expected is None);compare(actual,expected,labels);expected=actual
    return len(actual)
