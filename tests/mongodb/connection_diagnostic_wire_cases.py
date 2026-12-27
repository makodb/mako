"""Diagnostic commands on persistent/checksummed sockets and document sequences."""
from itertools import product
from bson import BSON
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame, exchange
from connection_diagnostic_cases import normalize


def requests(names=('buildInfo', 'buildinfo', 'connectionStatus')):
    for name in names:
        cases = [[('help',False),('help',False)], [('help',False),('help','bad')],
                 [('showPrivileges',False),('showPrivileges',False)], [(name,1)],
                 [('comment',rawdoc([('x',1),('x',False)]))]]
        for index,fields in enumerate(cases):
            for flags in [0,1,2,3]:
                yield [name,'persistent',index,flags],frame(rawdoc([(name,1)]+fields+[('$db','admin')]).raw,flags)
        for field,documents,before in product(['unknown','comment','showPrivileges'],[[],[{'x':1}]],[False,True]):
            yield [name,'sequence',field,len(documents),before],frame(BSON.encode({name:1,'$db':'admin'}),sequence=(field,documents),before=before)
        for fields,documents,flags in product([
                {'apiVersion':'2'},{'lsid':{}},{'help':True},{'maxTimeMS':-1},
                {'writeConcern':{}},{'$readPreference':{'mode':'bad'}},{'autocommit':False},{'$db':'a.b'}],
                [[],[{'x':1}]],[0,1,2,3]):
            command=BSON.encode({name:1,'$db':'admin',**fields})
            yield [name,'sequence precedence',str(fields),len(documents),flags],frame(command,flags,sequence=('unknown',documents))


def observe(rows,reference): pass


def connection_diagnostic_wire(addresses,client):
    expected=None;cases=list(requests())
    for address in reversed(addresses):
        rows=[{'case':label,'frame':data.hex(),'result':exchange(address,data)} for label,data in cases]
        observe(rows,expected is None)
        actual=[]
        for row in rows:
            result=row['result']
            actual.append({'closed':result['closed'],'replies':[
                {**reply,'reply':normalize(bytes.fromhex(reply['reply']),expected is None)} for reply in result['replies']]})
        if expected is not None:
            differences=[(cases[i][0],actual[i],expected[i]) for i in range(len(cases)) if actual[i]!=expected[i]]
            assert not differences,differences[:20]
        expected=actual
    return len(cases)
