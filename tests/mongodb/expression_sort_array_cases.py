"""Array sorting parser, comparator and evaluation differences against MongoDB 8.0."""
from functools import lru_cache
from itertools import product, permutations
from bson import BSON, Decimal128, Int64
from aggregate_cases import compare
from expression_iteration_cases import observe
from expression_sequence_cases import MODES
from expression_unary_cases import PARSER_OPERANDS
from comparison_cases import values as BSON_VALUES

ROW={'_id':0,'v':[3,1,2],'n':2,'a':7}
MISSING_SOURCE=object()

@lru_cache(maxsize=1)
def cases():
    cases=[]
    def add(kind,expr,modes=MODES[:3],collections=['rows'],source=MISSING_SOURCE):
     for mode,collection in product(modes,collections):cases.append((kind,expr,mode,collection,source))
    def sort(value='$v',spec=1):return {'$sortArray':{'input':value,'sortBy':spec}}
    for value in PARSER_OPERANDS:add('parser',{'$sortArray':value},collections=['rows','empty','missing'])
    for value in [{},{'input':'$v'},{'sortBy':1},{'input':'$v','sortBy':1,'other':0}]:
     add('parser',{'$sortArray':value},collections=['rows','empty','missing'])
    directions=[None,True,False,0,1,-1,2,1.0,-1.0,Int64(1),Int64(-1),float('nan'),float('inf'),'',[],{},'$a',
     Decimal128('1.000000000000000000000000000000001'),Decimal128('-1.000000000000000000000000000000001'),Decimal128('NaN')]
    for value,field in product(directions,[False,True]):
     add('directions',sort(spec={'a':value} if field else value),modes=MODES)
    for name in ['', '.', 'a.', '.a', 'a..b', '$a', 'a.$b', 'a.0', 'a.00', 'a.-1', 'a.b', 'a b']:
     add('paths_parser',sort(spec={name:1}),modes=MODES)
    for fields in [{'input':{'$makoUnknown':1},'sortBy':0,'unknown':0},
                   {'input':{'$size':1},'sortBy':0}, {'input':'$$missing','sortBy':{},'unknown':0}]:
     for order in permutations(fields):add('order',{'$sortArray':{k:fields[k] for k in order}})
    for value, literal, spec in product(BSON_VALUES,[False,True],[1,-1,{'a':1}]):
     add('values',sort({'$literal':value} if literal else '$v',spec),modes=MODES,source=value)
    arrays=[[],[1],[3,1,2],[[2],[1,5],[1],[]],[None,3,False,'x',{},[],[0]],
     [{'a':2},{'a':1},{},{'a':None},7,[{'a':0}]],
     [{'a':{'b':2}},{'a':{'b':1}},{'a.b':0},{'a':[{'b':-1}]},{'a':{'0':9}},{'a':[3,2]}],
     [{'a':{'b':2},'a.b':0},{'a':{'b':1},'a.b':4},{'a':{'b':0}}],
     [{'a':[9,2]},{'a':[1,7]},{'a':{'0':4}},{'a':{'00':3}},{'a':{'-1':0}}],
     [{'a':[{'b':4}]},{'a':[{'b':2}]},{'a':{'0':{'b':3}}},{'a':[0,{'b':1}]}]]
    for value,spec in product(arrays,[1,-1,{'a':1},{'a':-1},{'a.b':1},{'a.0':1},{'a.00':1},{'a.-1':1},{'a.0.b':1},{'a':1,'b':-1}]):
     add('ordering',sort('$v',spec),modes=MODES[:7],source=value)
    for length, pattern, desc in product([0,1,2,15,16,17,31,32,33,64,257],['equal','mixed','numeric'],[False,True]):
     value=[{'i':i,'a':0 if pattern=='equal' else i%3} for i in range(length)]
     spec={'a':-1 if desc else 1}
     if pattern=='numeric':
      value=[(int,Int64,float,lambda v:Decimal128(str(v)))[i%4](1) for i in range(length)]
      spec=-1 if desc else 1
     add('ties',sort('$v',spec),modes=MODES[:7],source=value)
    for value in [None,1,'$v','$missing','$$REMOVE',{'$size':1},{'$divide':[1,0]}]:
     for wrap in [lambda e:e,lambda e:{'$cond':[True,1,e]},lambda e:{'$ifNull':[1,e]},lambda e:{'$let':{'vars':{'unused':e},'in':1}}]:
      add('folding',wrap(sort(value)),modes=MODES,collections=['rows','empty','missing'])
    return cases

def run(addresses, client, name, selected):
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection[name]; connection.drop_database(db.name)
            db.rows.insert_one(ROW); db.create_collection('empty')
            previous = BSON.encode(ROW); actual = []
            for kind, expression, mode, collection, source in selected:
                row = ROW if source is MISSING_SOURCE else ROW | {'v': source}
                encoded = BSON.encode(row)
                if encoded != previous:
                    db.rows.delete_many({})
                    db.command({'insert': 'rows', 'documents': [row], 'bypassEmptyTsReplacement': True})
                    previous = encoded
                actual.append(observe(db, expression, mode, collection))
            compare(actual, expected, selected); expected = actual
            connection.drop_database(db.name)
    return len(selected)


def expression_sort_array_parser(addresses, client):
    return run(addresses, client, "expression_sort_array_parser", [row for row in cases() if row[0] == "parser"])

def expression_sort_array_directions(addresses, client):
    return run(addresses, client, "expression_sort_array_directions", [row for row in cases() if row[0] == "directions"])

def expression_sort_array_paths_parser(addresses, client):
    return run(addresses, client, "expression_sort_array_paths_parser", [row for row in cases() if row[0] == "paths_parser"])

def expression_sort_array_order(addresses, client):
    return run(addresses, client, "expression_sort_array_order", [row for row in cases() if row[0] == "order"])

def expression_sort_array_values(addresses, client):
    return run(addresses, client, "expression_sort_array_values", [row for row in cases() if row[0] == "values"])

def expression_sort_array_ordering(addresses, client):
    return run(addresses, client, "expression_sort_array_ordering", [row for row in cases() if row[0] == "ordering"])

def expression_sort_array_ties(addresses, client):
    return run(addresses, client, "expression_sort_array_ties", [row for row in cases() if row[0] == "ties"])

def expression_sort_array_folding(addresses, client):
    return run(addresses, client, "expression_sort_array_folding", [row for row in cases() if row[0] == "folding"])
