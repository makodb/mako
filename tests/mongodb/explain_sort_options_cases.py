from itertools import product

def requests():
    projections=[{}, {'_id':1,'a':1}, {'_id':0,'a':1}, {'a':1}, {'a':0}, {'_id':0},
        {'items':0}, {'obj.x':1,'a':1}, {'a.x':1}, {'a':1,'copy':'$a'},
        {'a':1,'answer':{'$add':['$a',1]}}, {'a':1,'items':{'$slice':1}}]
    for collection,level,sort,projection,options in product(['missing','empty','rows'],
            ['queryPlanner','executionStats','allPlansExecution'],[{'a':1},{'a':1,'_id':1},{'obj.x':1}],
            projections,[{}, {'limit':3}, {'skip':2}, {'skip':2,'limit':3}]):
        yield [collection,level,repr(sort),repr(projection),repr(options)],{
            'explain':{'find':collection,'filter':{'a':{'$gte':1}},'sort':sort,'projection':projection,
                       'hint':{'$natural':1},**options},'verbosity':level}

def setup(db):
    db.create_collection('empty')
    db.rows.insert_many([{'_id':i,'a':i%4,'items':[i%4,2],'obj':[{'x':i%2}]} for i in range(233)])


def observe(rows,reference):pass


def explain_sort_options(addresses,client):
    from explain_sort_cases import check
    return check(addresses,client,list(requests()),observe)
