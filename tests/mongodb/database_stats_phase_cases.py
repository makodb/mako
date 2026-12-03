"""Database stats aliases, numeric conversion and validation order."""
from bson import BSON, Decimal128, Int64
from aggregate_cases import compare
from bulk_write_cases import raw_command
from database_stats_cases import setup,stored,summary

def observe(rows,reference): pass

def database_stats_phases(addresses,client):
    pairs=[
        [('scale','x'),('freeStorage','x')], [('scale','x'),('unknown',1)],
        [('scale','x'),('readConcern',[])], [('scale','x'),('writeConcern',{})],
        [('scale','x'),('maxTimeMS',-1)], [('scale','x'),('help',True)],
        [('scale',0),('freeStorage','x')], [('scale',0),('readConcern',{'level':'majority'})],
        [('scale',0),('writeConcern',{})], [('scale',0),('maxTimeMS',-1)],
        [('scale',0),('help',True)], [('scale',0),('unknown',1)],
        [('help',True),('readConcern',[])], [('help',True),('readConcern',{'level':1})],
        [('help',True),('maxTimeMS',-1)], [('help',True),('writeConcern',{})],
        [('help',True),('$readPreference',None)], [('readConcern',{'level':1}),('unknown',1)],
        [('readConcern',{'level':1}),('writeConcern',{})], [('readConcern',{'level':1}),('maxTimeMS',-1)],
        [('apiVersion','1'),('apiStrict',True)],
    ]
    commands=[]
    for i,pair in enumerate(pairs):
        for reverse in [False,True]: commands.append((['pair',i,reverse],{'dbStats':1,**dict(reversed(pair) if reverse else pair)},None))
    for value in ['0.49','0.5','0.51','1.49','1.5','1.51','2.5','3.5','-1.5','9223372036854775807.5','1E+6000']:
        commands.append((['decimal_scale',value],{'dbStats':1,'scale':Decimal128(value)},None))
    for value in [Int64(9007199254740993),Int64(9223372036854775295),Int64(9223372036854775296)]:
        commands.append((['integer_scale',str(value)],{'dbStats':1,'scale':value},None))
    for patch in [{},{'help':True},{'scale':'x'},{'readConcern':{'level':'majority'}},{'apiVersion':'1','apiStrict':True}]:
        commands.append((['alias',str(patch)],{'dbstats':1,**patch},None))
    for patch in [{'scale':'x'},{'help':True},{'readConcern':[]},{'$readPreference':None}]:
        commands.append((['strict',str(patch)],{'dbStats':1,'apiVersion':'1','apiStrict':True,**patch},None))
    for name in ['a b','a.b','a/b','a\\b','a"b','a$valid','a'*64]:
        commands.append((['database',name],{'dbStats':1},name))
    expected=None
    for address in reversed(addresses):
        actual,labels,captures=[],[],[]
        with client(address) as connection:
            db=setup(connection,'populated');before=stored(db)
            for label,command,name in commands:
                database=name or db.name;reply=raw_command(address,database,command)
                value=summary(reply,name is None)
                captures.append({'case':label,'database':database,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'summary':value})
                actual.append(value);labels.append(label)
            assert stored(db)==before
            connection.drop_database(db.name)
        observe(captures,expected is None);compare(actual,expected,labels);expected=actual
    return len(actual)
