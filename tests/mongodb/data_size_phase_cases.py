"""dataSize validation boundaries and namespace routing."""
from bson import BSON
from aggregate_cases import compare
from bulk_write_cases import raw_command
from data_size_cases import setup,summary,stored
def observe(rows,reference):pass
def requests(ns):
    extras=[('bad_type',{'maxObjects':False}),('min_type',{'min':1}),('missing_max',{'min':{}}),
        ('unknown',{'unknown':1}),('estimate_type',{'estimate':'x'}),('help',{'help':True}),
        ('deadline',{'maxTimeMS':-1}),('rc_shape',{'readConcern':1}),('rc_level',{'readConcern':{'level':'unknown'}}),
        ('wc',{'writeConcern':{}}),('api',{'apiVersion':'1','apiStrict':True}),('routing',{'$readPreference':{}})]
    for i,(a,first) in enumerate(extras):
        for b,second in extras[i+1:]:
            for reverse in [False,True]:
                fields=[first,second] if not reverse else [second,first]
                yield [a,b,reverse],{'dataSize':ns,**fields[0],**fields[1]},None
    for value in [None,1,'','.rows','missing','db.','.x.y','bad db.rows','x'*64+'.rows','db..rows','db.rows\0x']:
        for extra in [{},{'unknown':1},{'maxObjects':False},{'help':True},{'min':{}},{'writeConcern':{}}]:
            yield ['namespace',repr(value),extra],{'dataSize':value,**extra},None
    for name in ['admin','other','bad db','bad.db','bad$db','x'*64]:
        for extra in [{},{'maxObjects':False},{'help':True}]:
            yield ['envelope_database',name,extra],{'dataSize':ns,**extra},name
    for estimate in [False,True]:
        for minimum,maximum in [(None,None),({},None),(None,{}),({'n':1},None),(None,{'n':4})]:
            yield ['null_bounds',repr(minimum),repr(maximum),estimate],{'dataSize':ns,'min':minimum,'max':maximum,'estimate':estimate},None

def data_size_phases(addresses,client):
    expected=None
    for address in reversed(addresses):
        actual,labels,captures=[],[],[]
        with client(address) as connection:
            db=setup(connection,'populated');before=stored(db)
            for label,command,database in requests(db.name+'.rows'):
                name=database or db.name;reply=raw_command(address,name,command);value=summary(reply)
                actual.append(value);labels.append(label)
                captures.append({'case':label,'database':name,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'summary':value})
            assert stored(db)==before;connection.drop_database(db.name)
        observe(captures,expected is None);compare(actual,expected,labels);expected=actual
    return len(actual)
