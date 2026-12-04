from itertools import product

def setup(db):
    db.rows.insert_one({'_id':0, 'payload':'x'*(9*1024*1024)})
    db.foreign.insert_many([{'_id':i,'payload':'x'*(9*1024*1024)} for i in range(2)])

def requests():
    sources=[('empty',[]),('null',None),('scalar',1),('object',{'x':1}),
             ('missing','$missing'),('one',[{'x':1}]),('bad_first',[1,{'x':1}]),
             ('bad_second',[{'x':1},1]),('null_second',[{'x':1},None]),
             ('array_second',[{'x':1},[]])]
    tails={'plain':[],'limit':[{'$limit':1}],'skip':[{'$skip':1}],
           'reject':[{'$match':{'x':0}}],'count':[{'$count':'n'}]}
    for (label,source),tail,batch in product(sources,tails,[0,1,101]):
        yield [label,tail,batch],{'aggregate':'rows','pipeline':[{'$lookup':{
            'pipeline':[{'$documents':source},*tails[tail]],'as':'joined'}},
            {'$project':{'_id':0,'joined':1}}],'cursor':{'batchSize':batch}}
    large={
        'group':{'from':'foreign','pipeline':[{'$group':{'_id':None,'rows':{'$push':'$$ROOT'}}}]},
        'projection':{'from':'foreign','pipeline':[{'$project':{'a':'$payload','b':'$payload'}}]},
        'documents':{'let':{'p':'$payload'},'pipeline':[{'$documents':[{'a':'$$p','b':'$$p'}]}]},
        'documents_group':{'let':{'p':'$payload'},'pipeline':[{'$documents':[{'a':'$$p'},{'a':'$$p'}]}, {'$group':{'_id':None,'rows':{'$push':'$$ROOT'}}}]},
        'documents_limit':{'let':{'p':'$payload'},'pipeline':[{'$documents':[{'a':'$$p','b':'$$p'},1]},{'$limit':1}]},
        'documents_reject':{'let':{'p':'$payload'},'pipeline':[{'$documents':[{'a':'$$p','b':'$$p'}]},{'$match':{'x':1}}]},
        'documents_nested':{'let':{'p':'$payload'},'pipeline':[{'$documents':[{'a':'$$p','b':'$$p'}]},{'$lookup':{'pipeline':[{'$documents':[{'x':1}]}],'as':'nested'}}]},
    }
    for label,batch,tail in product(large,[0,1,101],['size','count']):
        suffix={'$project':{'_id':0,'n':{'$size':'$joined'}}} if tail=='size' else {'$count':'n'}
        yield [label,batch,tail],{'aggregate':'rows','pipeline':[{'$lookup':{**large[label],'as':'joined'}},suffix],'cursor':{'batchSize':batch}}
