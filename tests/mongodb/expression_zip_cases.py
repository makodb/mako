"""Zip parsing, input/default evaluation and execution against MongoDB 8.0."""
from functools import lru_cache
from itertools import product, permutations
from aggregate_cases import compare
from comparison_cases import values as BSON_VALUES
from expression_iteration_cases import observe
from expression_sequence_cases import MODES
from expression_unary_cases import PARSER_OPERANDS

ROW = {'_id': 0, 'v': [1, 2], 'w': [3], 'n': 2, 'zero': 0, 'a': 7}

@lru_cache(maxsize=1)
def cases():
    cases=[]
    def add(kind,expr,modes=MODES[:3],collections=['rows'],**options):
     for mode,collection in product(modes,collections):cases.append((kind,expr,mode,collection,options))
    good={'inputs':['$v','$w']}
    for value in PARSER_OPERANDS:add('parser',{'$zip':value},collections=['rows','empty','missing'])
    for name in ['inputs','defaults','useLongestLength','unknown']:
     for value in [None,False,True,1,'x',[],{},'$v','$$missing',{'$makoUnknown':1},['$v'],['$v','$w']]:
      add('parser',{'$zip':good|{name:value}},collections=['rows','empty','missing'])
    for value in [{},{'inputs':[]},{'defaults':[]},{'inputs':[],'defaults':[1],'useLongestLength':True}]:add('parser',{'$zip':value})
    for fields in [
     {'inputs':[{'$makoUnknown':1}],'defaults':['$$missing'],'useLongestLength':1,'unknown':0},
     {'inputs':[{'$size':1}],'defaults':[{'$divide':[1,0]}],'useLongestLength':True},
    ]:
     for order in permutations(fields):add('order',{'$zip':{k:fields[k] for k in order}})
    for index,value in enumerate(BSON_VALUES):
     for literal,pair in product([False,True],[False,True]):
      operand={'$literal':value} if literal else '$v'
      add('values',{'$zip':{'inputs':[operand]+(['$w'] if pair else [])}},modes=MODES,source_index=index)
    inputs=[[],['$v'],['$v','$w'],['$w','$v'],[None,'$v'],['$absent','$v'],[1,None],
     [None,1],['$v',{'$size':'$n'}],[[],{'$size':'$n'}],[[],None],['$v','$v']]
    defaults=[None,[],[0],[0,1],['$absent','$$REMOVE'],[{'$size':'$n'},7],[7,{'$size':'$n'}],
     [{'$size':1},7],[{'$literal':{'a':1}},['$a']]]
    for arrays,default,longest in product(inputs,defaults,[False,True]):
     args={'inputs':arrays,'useLongestLength':longest}
     if default is not None:args['defaults']=default
     add('defaults',{'$zip':args},modes=MODES)
    for args in [
     {'inputs':['$v','$w'],'useLongestLength':True,'defaults':['$$REMOVE',7]},
     {'inputs':['$w','$v'],'useLongestLength':True,'defaults':['$$REMOVE',7]},
     {'inputs':['$v','$v'],'useLongestLength':True,'defaults':[{'$size':'$n'},7]},
     {'inputs':['$v','$w'],'useLongestLength':True,'defaults':[{'$size':'$n'},7]},
    ]:
     for wrapped in [lambda v:v,lambda v:{'$cond':[True,1,v]},lambda v:{'$let':{'vars':{'unused':v},'in':1}}]:
      add('folding',wrapped({'$zip':args}),modes=MODES)
    return cases

def run(addresses, client, name, cases):
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection[name]; connection.drop_database(db.name)
            db.rows.insert_one(ROW); db.create_collection('empty')
            actual, source = [], None
            for kind, expression, mode, collection, options in cases:
                index = options.get('source_index')
                if index != source:
                    db.rows.delete_many({}); row = ROW if index is None else ROW | {'v': BSON_VALUES[index]}
                    db.command({'insert': 'rows', 'documents': [row], 'bypassEmptyTsReplacement': True}); source = index
                actual.append(observe(db, expression, mode, collection))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_zip_parser(addresses, client):
    return run(addresses, client, 'expression_zip_parser', [c for c in cases() if c[0] == 'parser'])


def expression_zip_order(addresses, client):
    return run(addresses, client, 'expression_zip_order', [c for c in cases() if c[0] == 'order'])


def expression_zip_values(addresses, client):
    return run(addresses, client, 'expression_zip_values', [c for c in cases() if c[0] == 'values'])


def expression_zip_defaults(addresses, client):
    return run(addresses, client, 'expression_zip_defaults', [c for c in cases() if c[0] == 'defaults'])


def expression_zip_folding(addresses, client):
    return run(addresses, client, 'expression_zip_folding', [c for c in cases() if c[0] == 'folding'])


def expression_zip_missing(addresses, client):
    cases = []
    for default in ['$$REMOVE', '$absent', None]:
        zipped = {'$zip': {'inputs': ['$v', '$w'], 'useLongestLength': True, 'defaults': [0, default]}}
        inner = {'$arrayElemAt': [zipped, 1]}; element = {'$arrayElemAt': [inner, 1]}
        expressions = [zipped, inner, element, {'$type': element}, {'$eq': [element, None]},
            {'$map': {'input': inner, 'in': {'$type': '$$this'}}},
            {'$filter': {'input': inner, 'cond': True}}, {'$concatArrays': [inner, []]},
            {'$reverseArray': inner}, {'$setUnion': [inner, []]}, {'$indexOfArray': [inner, None]},
            {'$in': [None, inner]}, {'$reduce': {'input': inner, 'initialValue': 0, 'in': '$$this'}}]
        for expression, mode in product(expressions, MODES):
            cases.append(('missing', expression, mode, 'rows', {}))
    return run(addresses, client, 'expression_zip_missing', cases)
