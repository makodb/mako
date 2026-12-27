"""Allocation at the boundary between native groups and classic stages."""
import hashlib
from itertools import product
from pymongo.errors import OperationFailure
from aggregate_cases import compare


def expression_string_boundaries(addresses,client):
    cases=list(product([-32,-1,0,1],['direct','project_size','group_size','group_case','group_eq','native_case','array_size']))
    cases += [(0,kind) for kind in ['include','copy','drop','path','unused','root_size','getfield','conditional','conditional_read',
                                   'object_size','object_field','array_size_only','array_missing_path',
                                   'limit','skip_zero','skip_one','count','match_none','match_all','sort','native_drop']]
    expected=None
    for address in reversed(addresses):
        with client(address,socketTimeoutMS=600000) as connection:
            db=connection.expression_string_boundaries;connection.drop_database(db.name);actual=[]
            for offset,kind in cases:
                size=16*1024*1024+offset;chunks,tail=divmod(size,1024*1024)
                db.rows.delete_many({});db.rows.insert_one({'_id':0,'chunk':'x'*(1024*1024),'tail':'y'*tail})
                expr={'$concat':['$chunk']*chunks+['$tail']}
                if kind=='native_case':expr={'$toUpper':expr}
                if kind.startswith('object_'):expr={'a':expr}
                if kind in ['array_size_only','array_missing_path']:expr=[expr]
                pipeline=[{'$group':{'_id':None,'r':{'$first':expr}}}]
                if kind=='project_size':pipeline += [{'$project':{'r':{'$binarySize':'$r'}}}]
                elif kind=='group_size':pipeline += [{'$group':{'_id':None,'r':{'$first':{'$binarySize':'$r'}}}}]
                elif kind=='group_case':pipeline += [{'$group':{'_id':None,'r':{'$first':{'$toUpper':'$r'}}}}]
                elif kind=='group_eq':pipeline += [{'$group':{'_id':None,'r':{'$first':{'$eq':['$r','']}}}}]
                elif kind=='array_size':pipeline=[{'$group':{'_id':None,'r':{'$first':{'$size':{'$split':[expr,'y']}}}}}]
                elif kind=='include':pipeline += [{'$project':{'r':1}}]
                elif kind=='copy':pipeline += [{'$project':{'copy':'$r'}}]
                elif kind=='drop':pipeline += [{'$project':{'r':0}}]
                elif kind=='path':pipeline += [{'$project':{'x':'$r.a'}}]
                elif kind=='unused':pipeline += [{'$project':{'x':{'$literal':1}}}]
                elif kind=='root_size':pipeline += [{'$project':{'x':{'$bsonSize':'$$ROOT'}}}]
                elif kind=='getfield':pipeline += [{'$project':{'x':{'$getField':{'field':'r','input':'$$ROOT'}}}}]
                elif kind=='conditional':pipeline += [{'$project':{'x':{'$cond':['$_id','$r',1]}}}]
                elif kind=='conditional_read':pipeline += [{'$project':{'x':{'$cond':['$_id',1,'$r']}}}]
                elif kind=='object_size':pipeline += [{'$project':{'x':{'$bsonSize':'$r'}}}]
                elif kind=='object_field':pipeline += [{'$project':{'x':{'$binarySize':'$r.a'}}}]
                elif kind=='array_size_only':pipeline += [{'$project':{'x':{'$size':'$r'}}}]
                elif kind=='array_missing_path':pipeline += [{'$project':{'x':'$r.a'}}]
                elif kind=='limit':pipeline += [{'$limit':1}]
                elif kind=='skip_zero':pipeline += [{'$skip':0}]
                elif kind=='skip_one':pipeline += [{'$skip':1}]
                elif kind=='count':pipeline += [{'$count':'n'}]
                elif kind=='match_none':pipeline += [{'$match':{'_id':1}}]
                elif kind=='match_all':pipeline += [{'$match':{'_id':None}}]
                elif kind=='sort':pipeline += [{'$sort':{'_id':1}}]
                elif kind=='native_drop':pipeline += [{'$group':{'_id':None,'r':{'$sum':1}}}]
                try:
                    response=db.command({'aggregate':'rows','pipeline':pipeline,'cursor':{}})
                    result=response['cursor']['firstBatch']
                    for row in result:
                        for key,value in list(row.items()):
                            if isinstance(value,str):row[key]={'length':len(value),'sha256':hashlib.sha256(value.encode()).hexdigest()}
                    actual.append({'rows':result})
                except OperationFailure as error:actual.append({'code':error.code,'name':error.details.get('codeName')})
            compare(actual,expected,cases);expected=actual;connection.drop_database(db.name)
    return len(cases)
