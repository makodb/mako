"""Date construction timezone values and validation precedence."""
from itertools import product
from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from bson.datetime_ms import DatetimeMS
from bulk_write_cases import raw_command

def option_values():
    return [None,False,True,0,1,Int64(1),1.5,Decimal128('NaN'),Decimal128('1'),
            DatetimeMS(0),Timestamp(1,1),ObjectId('800000000000000000000000'),Binary(b'a'),
            Regex('a'),Code('return 1'),[],[1,2],{}, {'a':1,'b':[True,None]}, MinKey(),MaxKey(),
            '', 'UTC','utc','GMT','Z','UT','Etc/GMT+5','America/New_York','america/new_york',
            'UTC\0x','UTC\0',' UTC','UTC ','+00','-00','+05','+0530','+05:30','-03:30',
            '+24:00','+99:99','-99:99','+9999','+0','+5:30','+005','+005:30','++05',
            '+05:3','+05:300','+05:60','+05.30','05:30','+٠٥:٣٠','+０５:３０','bad-zone']

def capture(address, client, rows=None):
    if rows is None:rows=[]
    operands=[2020,None,True,None];options=option_values();assert len(options)==57
    with client(address) as connection:
        db=connection.date_from_parts_option_probe
        connection.drop_database(db.name)
        for index,option,mode,binding,first in product(range(4),range(len(options)),['field','group','group_key'],['constant','field','literal'],[0,101]):
            zone=options[option]
            document={'_id':0,'zero':0,'tz':zone}
            if index!=3:document['v']=operands[index]
            db.samples.replace_one({'_id':0},document,upsert=True)
            timezone={'$literal':zone} if binding!='field' else '$tz'
            year=({'$literal':operands[index]} if index!=3 else '$$REMOVE') if binding=='literal' else '$v'
            expression={'$dateFromParts':{'year':year,'timezone':timezone}}
            project={'$project':{'_id':0,'r':expression}}
            pipeline=[project]
            if mode=='group':pipeline=[{'$group':{'_id':None,'r':{'$first':expression}}},{'$project':{'_id':0,'r':1}}]
            elif mode=='group_key':pipeline=[{'$group':{'_id':expression}},{'$project':{'_id':0,'r':'$_id'}}]
            elif mode=='facet':pipeline=[{'$facet':{'result':[project]}}]
            command={'aggregate':'samples','pipeline':pipeline,'cursor':{'batchSize':first}}
            case=[index,option,mode,binding,first]
            row = {'case': case, 'requests': [], 'replies': [], 'trace': []}
            rows.append(row)
            cursor_id = None
            cursor_collection = None
            for _ in range(30):
                row['requests'].append(BSON.encode(command).hex())
                reply = raw_command(address, db.name, command)
                row['replies'].append(reply.raw.hex())
                body = BSON(reply.raw).decode()
                if not body['ok']:
                    if body['code'] == 43:
                        assert cursor_id is not None and body['errmsg'] == f'cursor id {cursor_id} not found'
                        body['errmsg'] = 'cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error', body])
                    if cursor_id is None or body['code'] == 43:
                        break
                else:
                    cursor = body['cursor']
                    cursor_id = cursor['id']
                    assert cursor['ns'].startswith(db.name + '.')
                    cursor_collection = cursor['ns'][len(db.name) + 1:]
                    row['trace'].append([bool(cursor_id), cursor['ns'],
                                         [BSON.encode(d).hex() for d in cursor.get('firstBatch', cursor.get('nextBatch'))]])
                    if not cursor_id:
                        break
                command = {'getMore': cursor_id, 'collection': cursor_collection,
                           'batchSize': max(first, 1)}
            else:
                raise AssertionError(('cursor did not exhaust', row['case']))
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    return [row['trace'] for row in rows]


def observe(rows, reference):
    pass


def date_from_parts_options(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        observe(rows, expected is None)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
