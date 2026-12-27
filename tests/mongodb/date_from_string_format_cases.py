"""MongoDB date string value reference cases."""
from itertools import product
from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from bson.codec_options import CodecOptions, DatetimeConversion
from bson.datetime_ms import DatetimeMS
from bulk_write_cases import raw_command
CODEC=CodecOptions(datetime_conversion=DatetimeConversion.DATETIME_AUTO, unicode_decode_error_handler="surrogateescape")

def observe(rows, reference):
    pass

def normalized(rows):
    return [row['trace'] for row in rows]

def capture(address, client, rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.date_from_string_format_probe
        connection.drop_database(db.name)
        for case,document,expression,mode,first in scenarios():
            db.samples.replace_one({'_id':0},document,upsert=True)
            project={'$project':{'_id':0,'r':expression}}
            pipeline=[project]
            if mode=='group':pipeline=[{'$group':{'_id':None,'r':{'$first':expression}}},{'$project':{'_id':0,'r':1}}]
            elif mode=='group_key':pipeline=[{'$group':{'_id':expression}},{'$project':{'_id':0,'r':'$_id'}}]
            elif mode=='facet':pipeline=[{'$facet':{'result':[project]}}]
            command={'aggregate':'samples','pipeline':pipeline,'cursor':{'batchSize':first}}
            row={'case':case,'requests':[],'replies':[],'trace':[]};rows.append(row)
            cursor_id=None
            for _ in range(30):
                row['requests'].append(BSON.encode(command).hex())
                reply=raw_command(address,db.name,command)
                row['replies'].append(reply.raw.hex());body=BSON(reply.raw).decode(CODEC)
                if not body['ok']:
                    if body['code']==43:
                        assert cursor_id is not None and body['errmsg']==f'cursor id {cursor_id} not found'
                        body['errmsg']='cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error',body])
                    if cursor_id is None or body['code']==43:break
                else:
                    cursor=body['cursor'];cursor_id=cursor['id']
                    assert cursor['ns'].startswith(db.name+'.')
                    cursor_collection=cursor['ns'][len(db.name)+1:]
                    row['trace'].append([bool(cursor_id),cursor['ns'],[BSON.encode(d).hex() for d in cursor.get('firstBatch',cursor.get('nextBatch'))]])
                    if not cursor_id:break
                command={'getMore':cursor_id,'collection':cursor_collection,'batchSize':max(first,1)}
            else:raise AssertionError(('cursor did not exhaust',case))
        connection.drop_database(db.name)
    return rows

def date_from_string_formats(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)

def pairs():
    result=[('2020-01-02','%Y-%m-%d'),('2020-1-2','%Y-%m-%d'),('20-1-2','%Y-%m-%d'),
        ('2020-01-02T03:04:05.123Z','%Y-%m-%dT%H:%M:%S.%LZ'),
        ('2020-01-02T03:04:05.1Z','%Y-%m-%dT%H:%M:%S.%LZ'),
        ('2020-01-02T03:04:05.1234Z','%Y-%m-%dT%H:%M:%S.%LZ'),
        ('2020-01-02 3:4:5','%Y-%m-%d %H:%M:%S'),
        ('2020-01-02','%Y-%m-%dT%H:%M:%S'),('2020-01-02','%Y-%m-%d%'),
        ('2020-01-02','%Y-%m-%d\0%Q'),('2020-01-02\0x','%Y-%m-%d'),
        ('2020-01-02','%Y-%m-%d '),(' 2020-01-02 ',' %Y-%m-%d '),
        ('2020/01/02','%Y-%m-%d'),('2020-01-02x','%Y-%m-%d'),
        ('2020-01-02%','%Y-%m-%d%%'),('2020-01-02%Y','%Y-%m-%d%%Y'),
        ('',''),('literal','literal'),('2020-01-02','2020-01-02'),
        ('2020','%Y'),('01-02','%m-%d'),('03:04:05','%H:%M:%S'),
        ('2020-01-02 03','%Y-%m-%d %H'),('2020-01-02 03:04','%Y-%m-%d %H:%M'),
        ('2020-01-02 123','%Y-%m-%d %L'),('0000-01-01','%Y-%m-%d'),
        ('9999-12-31','%Y-%m-%d'),('10000-01-01','%Y-%m-%d'),('-0001-01-01','%Y-%m-%d'),
        ('2020-00-01','%Y-%m-%d'),('2020-13-01','%Y-%m-%d'),('2020-01-00','%Y-%m-%d'),
        ('2020-01-32','%Y-%m-%d'),('2020-02-30','%Y-%m-%d'),
        ('2020-01-02 24:00:00','%Y-%m-%d %H:%M:%S'),
        ('2020-01-02 23:59:60','%Y-%m-%d %H:%M:%S')]
    for value in ['Jan','jan','JAN','January','january','JANUARY','Sept','Sep','September','Foo']:
        for token in ['%b','%B']:result.append((value+' 02 2020',token+' %d %Y'))
    for value in ['001','000','366','367','1','1000']:
        result.append(('2020-'+value,'%Y-%j'))
    for value in ['2020-01-1','2020-53-7','2021-53-7','2020-00-1','2020-54-1','2020-01-0','2020-01-8','2020-1-1']:
        result.append((value,'%G-%V-%u'))
    for value in ['Z','UTC','GMT','EST','+05:30','-0330','+05','+00','+99:99','330','-210','0','America/New_York']:
        for token in ['%z','%Z']:result.append(('2020-01-02 '+value,'%Y-%m-%d '+token))
    for token in 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ%012!':
        if token not in 'bBdGHjLmMSuVYzZ%':result.append(('2020-01-02 1','%Y-%m-%d %'+token))
    return result

def scenarios():
    inputs=pairs()
    for index,mode,binding,first,fallback in product(range(len(inputs)),['field','group','group_key','facet'],['field','format_constant','literal'],[0,101],[False,True]):
        value,fmt=inputs[index];document={'_id':0,'v':value,'fmt':fmt}
        args={'dateString':{'$literal':value} if binding=='literal' else '$v','format':'$fmt' if binding=='field' else {'$literal':fmt}}
        if fallback:args['onError']='bad-date'
        yield [index,mode,binding,first,fallback],document,{'$dateFromString':args},mode,first
