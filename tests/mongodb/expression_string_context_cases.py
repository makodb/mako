"""String expressions in updates, query movement, local scopes and cursors."""
from itertools import product
from bson import BSON
from aggregate_cases import compare
from expression_iteration_cases import observe
from expression_let_cases import local
from expression_sequence_cases import MODES
from expression_string_cases import OPERATORS, expression
from group_n_cases import traced


def expression_string_scopes(addresses, client):
    expressions=[]
    for op in OPERATORS:
        expressions += [local({'CURRENT':{'v':'$v'}},expression(op)),
                        {'$map':{'input':['$v','Aa:BB'],'as':'x','in':expression(op,'$$x')}},
                        local({'x':'$$arg'},[expression(op,'$$x'),expression(op,'$$ROOT.v')]),
                        {'$reduce':{'input':['$v','x'],'initialValue':'','in':{'$concat':['$$value','$$this']}}}]
    cases=list(product(expressions,MODES));expected=None
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.expression_string_scopes;connection.drop_database(db.name);db.rows.insert_one({'_id':0,'v':'AbC:DE'})
            actual=[observe(db,expr,mode,let={'arg':'XyZ'}) for expr,mode in cases]
            compare(actual,expected,cases);expected=actual;connection.drop_database(db.name)
    return len(cases)


def expression_string_updates(addresses, client):
    expressions=[expression(op) for op in OPERATORS]+[{'$concat':['$v',None]}, {'$split':['$v','']}, {'$toLower':'$missing'}]
    cases=list(product(expressions,[False,True],[False,True]));expected=None
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.expression_string_updates;connection.drop_database(db.name);actual=[]
            for expr,multi,upsert in cases:
                db.rows.delete_many({});db.missing.delete_many({})
                db.rows.insert_many([{'_id':i,'v':v} for i,v in enumerate(['AbC:DE',4,None])])
                command={'update':'rows','updates':[{'q':{},'u':[{'$set':{'r':expr}}],'multi':multi}]}
                reply=db.command(command)
                result={'n':reply['n'],'nModified':reply['nModified'],'errors':[(e['index'],e['code']) for e in reply.get('writeErrors',[])]}
                command['update']='missing';command['updates'][0].update(q={'_id':99},upsert=upsert)
                reply=db.command(command)
                result['missing']={'n':reply['n'],'nModified':reply['nModified'],'errors':[(e['index'],e['code']) for e in reply.get('writeErrors',[])],'upserted':reply.get('upserted',[])}
                actual.append((result,[BSON.encode(r).hex() for r in db.rows.find({}).sort('_id')],
                               [BSON.encode(r).hex() for r in db.missing.find({}).sort('_id')]))
            compare(actual,expected,cases);expected=actual;connection.drop_database(db.name)
    return len(cases)


def expression_string_composition(addresses, client):
    cases=list(product(['direct','rename','computed','literal'],OPERATORS,['match','project','group'],[0,1,101]));expected=None
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.expression_string_composition;connection.drop_database(db.name);actual=[]
            for prefix,op,suffix,batch in cases:
                db.rows.delete_many({});db.rows.insert_many([{'_id':i,'v':v} for i,v in enumerate(['AbC','aa:BB',None,4])])
                pipeline=[];operand='$v'
                if prefix=='rename':pipeline=[{'$project':{'w':'$v'}}];operand='$w'
                elif prefix=='computed':pipeline=[{'$set':{'v':{'$toUpper':'$v'}}}]
                elif prefix=='literal':operand={'$literal':'AbC'}
                expr=expression(op,operand)
                if suffix=='match':pipeline += [{'$match':{'$expr':expr}},{'$project':{'_id':1}}]
                elif suffix=='project':pipeline += [{'$project':{'_id':1,'r':expr}}]
                else:pipeline += [{'$group':{'_id':None,'r':{'$push':expr}}}]
                actual.append(traced(db,pipeline,batch=batch))
            compare(actual,expected,cases);expected=actual;connection.drop_database(db.name)
    return len(cases)
