"""Ordered generic fields, byte-valued databases and duplicate transaction fields."""
from itertools import product, combinations
import struct
from bson import BSON, Binary, Int64, Decimal128, Timestamp
from bson.raw_bson import RawBSONDocument
from raw_bson_string_cases import document, RawString
from transaction_command_raw_cases import wire_command

SID = {'id':Binary(bytes([234])*16,4)}
VALUES = [None,False,True,0,1,Int64(1),1.5,Decimal128('1.5'),'x',[],{},Binary(b'x'),SID['id'],Timestamp(1,2)]


def rawdoc(pairs):
    body = b''.join(document(**{key:value}).raw[4:-1] for key,value in pairs)
    return RawBSONDocument(struct.pack('<i',len(body)+5)+body+b'\0')


def requests():
    for name in ['commitTransaction','abortTransaction']:
        base = [(name,1)]
        end = [('$db','admin')]
        for field,value,extra in product(['stmtId','clientOperationKey','$clusterTime'],VALUES,
                [{},{'apiVersion':'1','apiStrict':True},{'lsid':SID,'txnNumber':Int64(1)},{'help':True}]):
            yield [name,'generic',field,str(value),str(extra)], rawdoc(base+[(field,value)]+list(extra.items())+end).raw
        for subtype,size in product([0,1,2,3,4,5,6,8,9,10,128],[0,1,16,32]):
            yield [name,'UUID',subtype,size], BSON.encode({name:1,'clientOperationKey':Binary(bytes(size),subtype),'$db':'admin'})
        clocks = [{},{'unknown':1},{'clusterTime':Timestamp(1,1),'unknown':1}]
        clocks += [{'clusterTime':v} for v in VALUES]
        clocks += [{'clusterTime':Timestamp(1,1),'signature':v} for v in VALUES]
        clocks += [{'clusterTime':Timestamp(1,1),'signature':{'hash':v,'keyId':Int64(0)}} for v in VALUES]
        clocks += [{'clusterTime':Timestamp(1,1),'signature':{'hash':Binary(bytes(20)),'keyId':v}} for v in VALUES+[float('nan'),float('inf'),1e30,Decimal128('NaN'),Decimal128('1E+30'),Int64(-1),Int64(2**63-1)]]
        clocks += [{'clusterTime':Timestamp(1,1),'signature':{'hash':Binary(bytes(n),subtype),'keyId':Int64(0),'unknown':1}} for subtype,n in product([0,4],[0,16,20,32])]
        for i,clock in enumerate(clocks):
            yield [name,'clock',i],BSON.encode({name:1,'$clusterTime':clock,'$db':'admin'})
        dbs = [None,False,1,Int64(1),[],{},Timestamp(1,1),RawString(b'a\xff'),RawString(b'a\xff b'),RawString(b'a\xff.b'),
               '', 'a.b','a b','a\0b','a'*64,'é'*32,'a'*64+'.','a\0'+64*'a']
        for i,value in enumerate(dbs):
            for other in [[],[('help',True)],[('apiVersion','2')],[('lsid',{})],[('unexpected',1)]]:
                for reverse in [False,True]:
                    fields = [('$db',value)]+other
                    if reverse:fields.reverse()
                    yield [name,'database',i,str(other),reverse],rawdoc(base+fields).raw
        for other in [[],[('apiVersion','2')],[('lsid',{})],[('unexpected',1)],[('help',True)]]:
            yield [name,'missing database',str(other)],rawdoc(base+other).raw
        generic = [('help',False),('apiVersion','1'),('apiStrict',False),('apiDeprecationErrors',False),
                   ('lsid',SID),('txnNumber',Int64(1)),('txnRetryCounter',0),('autocommit',False),
                   ('startTransaction',False),('startOrContinueTransaction',False),('coordinator',False),
                   ('stmtId',1),('comment',{}),('maxTimeMS',0),('readConcern',{}),('writeConcern',{}),
                   ('$readPreference',{'mode':'primary'}),('clientOperationKey',SID['id']),
                   ('$clusterTime',{'clusterTime':Timestamp(1,1)}),('$db','admin'),('recoveryToken',{}),
                   ('commitTimestamp',Timestamp(1,1)),('unknown',1),(name,1)]
        for field,value in generic:
            for first,second in [(value,value),(None,value),(value,None),('bad',value),(value,'bad')]:
                fields = [(field,first),(field,second)]
                suffix = [] if field=='$db' else end
                for prefix in [[],[('lsid',{})],[('apiVersion','2')]]:
                    yield [name,'duplicate',field,str(first),str(second),str(prefix)],rawdoc(base+prefix+fields+suffix).raw
        nested = [('recoveryToken','recoveryShardId','shard0'),('lsid','id',SID['id']),
                  ('lsid','uid',Binary(bytes(32))),('$clusterTime','clusterTime',Timestamp(1,1)),
                  ('readConcern','level','local'),('readConcern','afterClusterTime',Timestamp(1,1)),
                  ('writeConcern','w',1),('$readPreference','mode','primary')]
        for outer,field,value in nested:
            for first,second in [(value,value),(None,value),(value,None),('bad',value),(value,'bad')]:
                fields=[(field,first),(field,second)]
                if outer=='lsid' and field!='id':fields.insert(0,('id',SID['id']))
                for prefix in [[],[('unknown',1)]]:
                    for metadata in [[],[('lsid',SID),('txnNumber',Int64(1))]]:
                        yield [name,'nested duplicate',outer,field,str(first),str(second),str(prefix),str(metadata)],rawdoc(base+metadata+[(outer,rawdoc(prefix+fields))]+end).raw
        for field,value in [('hash',Binary(bytes(20))),('keyId',Int64(0)),('unknown',1)]:
            for first,second in [(value,value),(None,value),('bad',value)]:
                signature=rawdoc([(field,first),(field,second)]+([] if field=='hash' else [('hash',Binary(bytes(20)))])+([] if field=='keyId' else [('keyId',Int64(0))]))
                clock=rawdoc([('clusterTime',Timestamp(1,1)),('signature',signature)])
                yield [name,'signature duplicate',field,str(first),str(second)],rawdoc(base+[('$clusterTime',clock)]+end).raw


def observe(rows,reference): pass


def transaction_generic_commands(addresses,client):
    cases=list(requests());expected=None
    for address in reversed(addresses):
        rows=[]
        for label,command in cases:
            rows.append({'case':label,'command':command.hex(),'reply':wire_command(address,command).hex()})
        observe(rows,expected is None)
        actual=[row['reply'] for row in rows]
        if expected is not None:
            differences=[(i,cases[i][0],actual[i],expected[i]) for i in range(len(actual)) if actual[i]!=expected[i]]
            assert not differences,differences[:20]
        expected=actual
    return len(cases)
