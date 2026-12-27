"""Cross-command regressions for raw concern strings and NUL write modes."""
from bson import BSON
from bulk_write_cases import raw_command
from raw_bson_string_cases import document, RawString
from transaction_command_raw_cases import wire_command


def observe(rows, reference): pass


def transaction_shared_metadata(addresses, client):
    expected = None
    for address in reversed(addresses):
        actual = []; captures = []
        with client(address) as connection:
            db = connection.transaction_shared_metadata
            connection.drop_database(db.name)
            db.rows.insert_one({'_id':0,'n':1})
            db.rows.create_index('n',name='n_idx')
            writes = [
                (db.name, {'insert':'rows','documents':[{'_id':1}]}),
                (db.name, {'update':'rows','updates':[{'q':{},'u':{'$inc':{'n':1}}}]}),
                (db.name, {'delete':'rows','deletes':[{'q':{},'limit':0}]}),
                (db.name, {'findAndModify':'rows','query':{},'update':{'$inc':{'n':1}}}),
                ('admin', {'bulkWrite':1,'ops':[{'insert':0,'document':{'_id':1}}],'nsInfo':[{'ns':db.name+'.rows'}]}),
                (db.name, {'create':'new'}),
                (db.name, {'createIndexes':'rows','indexes':[{'key':{'n':-1},'name':'new'}]}),
                (db.name, {'dropIndexes':'rows','index':'n_idx'}),
                (db.name, {'drop':'rows'}),
                (db.name, {'dropDatabase':1}),
                ('admin', {'renameCollection':db.name+'.rows','to':db.name+'.new'}),
            ]
            concerns = [document(w='a\0b'),document(w=RawString(b'a\0\xff')),
                document(w='a\0b',unknown=1),document(unknown=1,w='a\0b'),document(w='a\0b',j=True,fsync=True)]
            for database, command in writes:
                for concern in concerns:
                    encoded = BSON.encode({**command,'writeConcern':concern,'$db':database})
                    reply = wire_command(address,encoded)
                    actual.append(reply.hex()); captures.append({'command':encoded.hex(),'reply':reply.hex()})
                    assert list(db.rows.find()) == [{'_id':0,'n':1}]
                    assert sorted(db.list_collection_names()) == ['rows']
                    assert sorted(row['name'] for row in db.rows.list_indexes()) == ['_id_','n_idx']
            reads = [{'dbStats':1}, {'collStats':'rows'}, {'dataSize':db.name+'.rows'}, {'endSessions':[]}]
            for command in reads:
                for key in ['level','provenance']:
                    for value in [RawString(b'x\xff'), 'a\0b']:
                        encoded = BSON.encode({**command,'readConcern':document(**{key:value}),'$db':db.name})
                        reply = wire_command(address,encoded)
                        actual.append(reply.hex()); captures.append({'command':encoded.hex(),'reply':reply.hex()})
            connection.drop_database(db.name)
        observe(captures, expected is None)
        if expected is not None:
            differences = [(i,actual[i],expected[i]) for i in range(len(actual)) if actual[i] != expected[i]]
            assert not differences, differences
        expected = actual
    assert len(actual) == 71
    return len(actual)
