"""Raw BSON structure, diagnostic context, envelope order and connection reuse."""
import struct
import json
from pathlib import Path
from itertools import product
from bson import BSON, Code, ObjectId
from aggregate_cases import compare
from compression_cases import exchange
from compression_wire import compressed
from transaction_generic_wire_cases import crc32c


def observe(rows, reference):
    """Retain original requests and complete response frames."""


def rawdoc(elements, declared=None, terminator=b'\0'):
    data=b''.join(elements)+terminator
    return struct.pack('<i',len(data)+4 if declared is None else declared)+data


def element(kind, value, key=b'comment'):
    return bytes([kind])+key+b'\0'+value


def fields(value):
    return BSON.encode(value)[4:-1]


PREFIX=fields({'ping':1,'$db':'admin'})


def raw_message(body, flags=0, sequence=None, before=False, legacy=False, extra=b''):
    if legacy:
        payload=struct.pack('<i',0)+b'admin.$cmd\0'+struct.pack('<ii',0,-1)+body+extra
        return struct.pack('<iiii',16+len(payload),1,0,2004)+payload
    sections=b'\0'+body
    if sequence is not None:
        name, documents=sequence
        contents=name+b'\0'+b''.join(documents)
        section=b'\1'+struct.pack('<i',4+len(contents))+contents
        sections=section+sections if before else sections+section
    payload=struct.pack('<I',flags)+sections+extra
    data=struct.pack('<iiii',16+len(payload)+(4 if flags&1 else 0),1,0,2013)+payload
    return data+struct.pack('<I',crc32c(data)) if flags&1 else data


def documents():
    cases=[]
    def add(label,value):cases.append((label,value))
    good=BSON.encode({'ping':1,'$db':'admin'})
    for size in range(5):add(['short',size],good[:size])
    for length in [-2147483648,-1,0,1,4,5,6,len(good)-1,len(good),len(good)+1,16*1024*1024+32769,2147483647]:
        add(['root_length',length],struct.pack('<i',length)+good[4:])
    for end in [1,127,255]:add(['root_terminator',end],good[:-1]+bytes([end]))
    add(['early_eoo'],rawdoc([PREFIX,b'\0trailing']))
    add(['missing_field_terminator'],rawdoc([PREFIX,b'\x10comment']))
    fixed={0:0,1:8,6:0,7:12,8:1,9:8,10:0,16:4,17:8,18:8,19:16,127:0,255:0}
    for kind,width in fixed.items():
        for length in sorted({0,max(0,width-1),width,width+1}):
            add(['fixed',kind,length],rawdoc([PREFIX,element(kind,b'\0'*length)]))
    for kind in [20,32,128,254]:add(['unknown_type',kind],rawdoc([PREFIX,element(kind,b'')]))
    for value in [0,1,2,127,255]:add(['boolean',value],rawdoc([PREFIX,element(8,bytes([value]))]))
    for kind,length,tail in product([2,13,14],[-1,0,1,2,4,2147483647],[b'',b'\0',b'A\0',b'ABC\0',b'\xff\0']):
        add(['string',kind,length,tail.hex()],rawdoc([PREFIX,element(kind,struct.pack('<i',length)+tail)]))
    for kind in [3,4]:
        nested=[b'',b'\0',struct.pack('<i',0),rawdoc([]),rawdoc([],4),rawdoc([],6),rawdoc([],5,b'x'),rawdoc([element(8,b'\x02',b'x')])]
        for index,value in enumerate(nested):add(['nested',kind,index],rawdoc([PREFIX,element(kind,value)]))
    for count,subtype,tail in product([-1,0,1,4,2147483647],[0,2,128],[b'',b'\0',b'ABCD',struct.pack('<i',0),struct.pack('<i',1)+b'X']):
        add(['binary',count,subtype,tail.hex()],rawdoc([PREFIX,element(5,struct.pack('<iB',count,subtype)+tail)]))
    for data in [b'',b'\0',b'\0\0',b'x\0i\0',b'x\0z\0',b'\xff\0\xff\0',b'x\0unterminated']:
        add(['regex',data.hex()],rawdoc([PREFIX,element(11,data)]))
    for length,tail in product([-1,0,1,2,2147483647],[b'',b'\0',b'x\0',b'x\0'+b'\0'*11,b'x\0'+b'\0'*12]):
        add(['dbref',length,len(tail)],rawdoc([PREFIX,element(12,struct.pack('<i',length)+tail)]))
    scope=fields({'comment':Code('x',{'x':1})})
    offset=len(b'\x0fcomment\0')
    for length in [-1,0,4,5,13,14,15,len(scope)-offset-1,len(scope)-offset,len(scope)-offset+1,2147483647]:
        add(['scope_length',length],rawdoc([PREFIX,scope[:offset]+struct.pack('<i',length)+scope[offset+4:]]))
    for size in range(0,len(scope)-offset):add(['scope_truncated',size],rawdoc([PREFIX,scope[:offset+size]]))
    for prefix in [b'',fields({'_id':1}),fields({'_id':'a\n"b'}),fields({'_id':ObjectId('000000000000000000000001')}),fields({'_id':{'a':1}})]:
        for name in [b'x',b'quote"slash\\\n',b'\xff',b'\xc2\x80']:
            inner=rawdoc([element(8,b'\x02',name)])
            add(['context',prefix.hex(),name.hex()],rawdoc([PREFIX,prefix,element(3,inner)]))
    return cases


def messages():
    cases=[(label,raw_message(body)) for label,body in documents()]
    bad=rawdoc([PREFIX,element(8,b'\x02')])
    hello_bad=rawdoc([fields({'hello':1}),element(8,b'\x02')])
    for algorithm,flags in product([None,1,2,3],[0,1,2,3]):
        data=raw_message(bad,flags)
        cases.append((['compression_flags',algorithm,flags],compressed(data,algorithm) if algorithm else data))
    for sequence_bad,before,flags in product([rawdoc([element(8,b'\x02',b'x')]),rawdoc([],4),rawdoc([],6)],[False,True],[0,1,2,3]):
        command=BSON.encode({'ping':1,'$db':'admin'})
        cases.append((['sequence',sequence_bad.hex(),before,flags],raw_message(command,flags,(b'unknown',[sequence_bad]),before)))
    for body,extra in product([BSON.encode({'ping':1,'$db':'admin'}),bad],[b'\xff',b'\0'+bad,b'\1\0\0\0\0',b'\2\0']):
        cases.append((['following_section',body.hex(),extra.hex()],raw_message(body,extra=extra)))
    for algorithm in [None,1,2,3]:
        data=raw_message(hello_bad,legacy=True)
        cases.append((['legacy',algorithm],compressed(data,algorithm) if algorithm else data))
    return cases


def wire_bson_structure(addresses, client):
    cases=messages();expected=None
    pending=json.loads(Path(__file__).with_name('wire_bson_pending.json').read_text())
    for address in reversed(addresses):
        rows=[];actual=[]
        try:
            for label,data in cases:
                row={'case':label};rows.append(row)
                result=exchange(address,data,row);row['result']=result;actual.append(result)
        finally:
            observe(rows,expected is None)
        if expected is not None:
            differences=[{'case':cases[i][0],'mako':actual[i],'reference':expected[i]}
                         for i in range(len(cases)) if actual[i]!=expected[i]]
            assert differences==pending, differences[:12]
        expected=actual
    return len(cases)-len(pending)


def envelope_messages():
    good=BSON.encode({'ping':1,'$db':'admin'})
    bad=rawdoc([PREFIX,element(8,b'\x02')])
    cases=[]
    for flags in [0,1,2,3]:
        for suffix in [b'',b'\0',b'\xff',b'\0'+good,b'\1',b'\1\0',b'\1\0\0',b'\1\0\0\0',b'\2\0']:
            data=struct.pack('<I',flags)+suffix
            framed=struct.pack('<iiii',16+len(data)+(4 if flags&1 else 0),1,0,2013)+data
            if flags&1:framed+=struct.pack('<I',crc32c(framed))
            cases.append((['sections',flags,suffix.hex()],framed))
        for length in [-2147483648,-1,0,1,3,4,5,6,9,2147483647]:
            data=raw_message(good,flags,extra=b'\1'+struct.pack('<i',length)+b'\0')
            cases.append((['sequence_size',flags,length],data))
        for name in [b'',b'.',b'a.b',b'comment',b'unknown',b'\xff']:
            cases.append((['sequence_name',flags,name.hex()],raw_message(good,flags,(name,[BSON.encode({})]))))
        for body in [good,bad]:
            if flags&1:
                data=raw_message(body,flags);data=data[:-1]+bytes([data[-1]^1])
                cases.append((['bad_checksum',flags,body==bad],data))
        sequences=[]
        for index in range(3):
            part=b's'+str(index).encode()+b'\0'
            sequences.append(b'\1'+struct.pack('<i',len(part)+4)+part)
        for count in [1,2,3]:
            cases.append((['sequence_count',flags,count],raw_message(good,flags,extra=b''.join(sequences[:count]))))
        duplicate=b'\1'+struct.pack('<i',6)+b'x\0'
        cases.append((['duplicate_sequence',flags],raw_message(good,flags,extra=duplicate*2)))
    for kind,depth,flags,legacy in product(['object','array','scope'],[0,31,32,99,100,198,199,200,201],[0,1],[False,True]):
        child=rawdoc([element(8,b'\x02',b'x')])
        for _ in range(depth):
            if kind=='scope':
                code=struct.pack('<i',2)+b'x\0'+child
                child=rawdoc([element(15,struct.pack('<i',len(code)+4)+code,b'a')])
            else:child=rawdoc([element(3 if kind=='object' else 4,child,b'a')])
        prefix=fields({'hello':1}) if legacy else PREFIX
        cases.append((['depth_error',kind,depth,flags,legacy],raw_message(rawdoc([prefix,element(3,child)]),flags,legacy=legacy)))
    return cases


def wire_bson_envelopes(addresses, client):
    cases=envelope_messages();expected=None
    for address in reversed(addresses):
        rows=[];actual=[]
        try:
            for label,data in cases:
                row={'case':label};rows.append(row)
                result=exchange(address,data,row);row['result']=result;actual.append(result)
        finally:observe(rows,expected is None)
        compare(actual,expected,[label for label,_ in cases]);expected=actual
    return len(cases)


def wire_bson_limits(addresses, client):
    cases=[]
    for mode,delta,algorithm in product(['body','sequence','legacy'],[16383,16384,16385,32767,32768,32769],[1,2,3]):
        command={'hello':1,'comment':b''} if mode=='legacy' else {'ping':1,'$db':'admin','comment':b''}
        size=16*1024*1024+delta
        command['comment']=b'X'*(size-len(BSON.encode(command)))
        body=BSON.encode(command);assert len(body)==size
        if mode=='sequence':
            message=raw_message(BSON.encode({'ping':1,'$db':'admin'}),sequence=(b'unknown',[body]))
        else:message=raw_message(body,legacy=mode=='legacy')
        cases.append(([mode,delta,algorithm],compressed(message,algorithm)))
    expected=None
    for address in reversed(addresses):
        rows=[];actual=[]
        try:
            for label,data in cases:
                row={'case':label};rows.append(row)
                result=exchange(address,data,row);row['result']=result;actual.append(result)
        finally:observe(rows,expected is None)
        compare(actual,expected,[label for label,_ in cases]);expected=actual
    return len(cases)


def comment_messages():
    limit=16*1024*1024+16384
    cases=[]
    for kind,delta in product(['binary','string','object','array'],[-1,0,1]):
        def value(size):
            if kind=='binary':return b'X'*size
            if kind=='string':return 'X'*size
            if kind=='object':return {'x':'X'*size}
            return ['X'*size]
        payload=value(limit+delta-len(BSON.encode({'comment':value(0)})))
        assert len(BSON.encode({'comment':payload}))==limit+delta
        command={'ping':1,'$db':'admin','comment':payload}
        cases.append((['comment_size',kind,delta],compressed(raw_message(BSON.encode(command)),3)))
    payload=b'X'*(limit+1-len(BSON.encode({'comment':b''})))
    issues=[('valid',{}),('missing_db',{}),('null_db',{'$db':None}),('wrong_db',{'$db':1}),
            ('api',{'apiVersion':'2'}),('session',{'lsid':'bad'}),('unknown',{'unknownField':1}),
            ('help',{'help':True}),('concern',{'readConcern':4})]
    for name,(issue,extra),before in product(['ping','hello','find','madeUp'],issues,[False,True]):
        command={name:'rows' if name=='find' else 1}
        if issue!='missing_db':command['$db']='admin'
        if before:command.update(extra)
        command['comment']=payload
        if not before:command.update(extra)
        cases.append((['comment_phase',name,issue,before],compressed(raw_message(BSON.encode(command)),3)))
    return cases


def wire_bson_comments(addresses, client):
    cases=comment_messages();expected=None
    for address in reversed(addresses):
        rows=[];actual=[]
        try:
            for label,data in cases:
                row={'case':label};rows.append(row)
                result=exchange(address,data,row);row['result']=result;actual.append(result)
        finally:observe(rows,expected is None)
        compare(actual,expected,[label for label,_ in cases]);expected=actual
    return len(cases)
