"""Zip missing slots across pipeline serialization and expression boundaries."""
from aggregate_cases import compare
from group_n_cases import traced


def expression_zip_pipeline(addresses, client):
    z={'$arrayElemAt':[{'$zip':{'inputs':[[1],[],[3]],'useLongestLength':True,'defaults':[0,'$$REMOVE',0]}},0]}
    queries=[{}, {'v':[1,3]}, {'v':[1,None,3]}, {'v.1':3}, {'v.2':3}, {'v.1':None}, {'v':None},
     {'v.1':{'$exists':True}}, {'v.2':{'$exists':True}}, {'v':{'$size':2}}, {'v':{'$size':3}},
     {'$expr':{'$eq':[{'$size':'$v'},3]}}, {'v':{'$elemMatch':{'$eq':None}}}]
    expressions=[ '$v',{'$size':'$v'}, {'$type':{'$arrayElemAt':['$v',1]}},
     {'$arrayToObject':{'$zip':{'inputs':[['a','b'],[1]],'useLongestLength':True,'defaults':[0,'$$REMOVE']}}},
     {'$firstN':{'input':'$v','n':3}}, {'$lastN':{'input':'$v','n':3}},
     {'$minN':{'input':'$v','n':3}}, {'$maxN':{'input':'$v','n':3}},
     {'$allElementsTrue':['$v']},{'$anyElementTrue':['$v']},
     {'$min':'$v'},{'$max':'$v'},{'$sum':'$v'},{'$avg':'$v'},
     {'$setUnion':['$v',[None]]},{'$setDifference':['$v',[None]]},
     {'$setIntersection':['$v',[None]]},{'$objectToArray':{'$arrayToObject':{'$zip':{'inputs':[['a','b'],[1]],'useLongestLength':True,'defaults':[0,'$$REMOVE']}}}}]
    cases=[]
    for query in queries:cases.append(('match',[{'$project':{'v':z}},{'$match':query}]))
    for expr in expressions:cases.append(('expression',[{'$project':{'v':z}},{'$project':{'r':expr}}]))
    for extra in [[],[{'$unwind':{'path':'$v','includeArrayIndex':'i','preserveNullAndEmptyArrays':True}}],
     [{'$sort':{'v':1}}],[{'$group':{'_id':'$v','r':{'$push':'$v'}}}],
     [{'$project':{'v.a':1}}],[{'$project':{'v.a':{'$literal':7}}}]]:cases.append(('pipeline',[{'$project':{'v':z}}]+extra))

    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_zip_pipeline; connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0})
            actual = [traced(db, pipeline) for kind, pipeline in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
