from itertools import product
from bson import Binary,Code,Decimal128,Int64,Regex,Timestamp

def requests():
    base={'from':'foreign','localField':'key','foreignField':'key','as':'joined'}
    values=[None,False,True,0,1,Int64(1),1.5,Decimal128('1.5'),'','x','a.b','$x','a\0b',[],{},
        {'x':1},Binary(b'x'),Timestamp(1,2),Regex('x'),Code('x')]
    specs=[('basic',base),('pipeline_all',{'from':'foreign','pipeline':[],'as':'joined'}),
        ('pipeline_match',{'from':'foreign','pipeline':[{'$match':{'key':1}}],'as':'joined'}),
        ('pipeline_binding',{'from':'foreign','let':{'x':'$key'},'pipeline':[{'$match':{'$expr':{'$eq':['$key','$$x']}}}],'as':'joined'}),
        ('documents',{'pipeline':[{'$documents':[{'key':1}]}],'as':'joined'})]
    specs += [(f'operand-{index}',value) for index,value in enumerate(values)]
    specs += [(f'omitted-{field}',{name:value for name,value in base.items() if name!=field}) for field in base]
    for field,value in product(['from','localField','foreignField','as','let','pipeline','unknown'],values):
        specs.append((f'{field}-{repr(value)}',{**base,field:value}))
    specs += [('pipeline-stage-'+repr(value),{**base,'pipeline':[value]}) for value in values]
    specs += [('pipeline-stage-'+stage,{**base,'pipeline':[{stage:operand}]}) for stage,operand in
        [('$match',{}),('$limit',1),('$out','target'),('$merge','target'),('$lookup',base),('$documents',[]),('$missing',{})]]
    specs += [('from-object-'+repr(value),{**base,'from':value}) for value in
        [{'db':'lookup_envelopes','coll':'foreign'},{'db':'local','coll':'oplog.rs'},{'db':'admin','coll':'system.version'},{'coll':'foreign'},{'db':'lookup_envelopes'}]]
    for (label,spec),collection,batch,api in product(specs,['rows','empty','missing'],[0,101],[{}, {'apiVersion':'1','apiStrict':True}]):
        yield [label,collection,batch,bool(api)],{'aggregate':collection,'pipeline':[{'$lookup':spec}],
            'cursor':{'batchSize':batch},**api}

def setup(db):
    db.rows.insert_many([{'_id':0,'key':1},{'_id':1,'key':None}])
    db.foreign.insert_many([{'_id':10,'key':1},{'_id':11},{'_id':12,'key':[1,2]}])
    db.create_collection('empty')
