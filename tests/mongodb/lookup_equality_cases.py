from itertools import product
from bson import Binary,Decimal128,Regex,Int64

def documents():
    values=[None,[],[None],[1],[1,2],[[1]],[[1],[2]],[[],1],[None,[]],1,1.0,Int64(1),
        Decimal128('1'),float('nan'),Decimal128('NaN'),'1','a','abc',Regex('a'),Regex('a','i'),
        {'x':1},{'x':[1]},True,False,Binary(b'x'),[[None]],[{},None],{},[1,1]]
    rows=[{'_id':0,'out':7,'joined':'old'}]
    rows += [{'_id':index+1,'key':value,'out':[{'joined':'old'}],'joined':'old'} for index,value in enumerate(values)]
    rows += [{'_id':index+len(rows),'a':value,'out':{'kept':1,'joined':'old'}} for index,value in enumerate([
        {'b':1},[{'b':1},{'b':2}],[{}, {'b':1}],[{'b':[1,2]}, {'b':[]}],None,{},
        [[{'b':1}]],{'b':{'c':1}},[{'b':None},{}]])]
    return rows

def requests():
    for foreign,(local_field,foreign_field),output,mode,batch in product(
            ['foreign_plain','foreign_key','foreign_nested'],
            [('key','key'),('a.b','key'),('a.b','a.b'),('key','a.b'),('key.0','key'),('a.0.b','key')],
            ['joined','out.joined','key','a.b'],['basic','pipeline_empty'],[0,1,101]):
        lookup={'from':foreign,'localField':local_field,'foreignField':foreign_field,'as':output}
        if mode=='pipeline_empty':lookup['pipeline']=[]
        yield [foreign,local_field,foreign_field,output,mode,batch],{
            'aggregate':'rows','pipeline':[{'$sort':{'_id':1}},{'$lookup':lookup}],
            'cursor':{'batchSize':batch}}

def setup(db):
    rows=documents();db.rows.insert_many(rows)
    for name in ['foreign_plain','foreign_key','foreign_nested']:db[name].insert_many(rows)
    db.foreign_key.create_index('key',name='join_key')
    db.foreign_nested.create_index('a.b',name='join_nested')
