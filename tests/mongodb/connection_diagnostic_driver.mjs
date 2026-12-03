import assert from 'node:assert/strict';
import {MongoClient, BSON} from 'mongodb';

const results=[];
for (const [index,address] of JSON.parse(process.argv[2]).entries()) {
    const client=new MongoClient(`mongodb://${address}`,{directConnection:true,retryWrites:false,monitorCommands:true});
    const requests=[];
    client.on('commandStarted',event=>requests.push({name:event.commandName,command:event.command}));
    await client.connect();
    const session=client.startSession();
    const result=[];
    try {
        for (const method of ['buildInfo','serverInfo']) {
            const info=await client.db('admin').admin()[method]();
            assert.equal(info.maxBsonObjectSize,16*1024*1024);
            assert.equal(info.bits,64);
            assert.equal(info.versionArray[0],8);
            if (index===0) {
                assert.match(info.version,/^8\.0\.0-mako-/);
                assert.deepEqual(info.storageEngines,['sto-rocksdb']);
                assert.equal(info.javascriptEngine,'none');
                assert.match(info.buildEnvironment.rustc,/^rustc /);
            } else {
                assert.equal(info.version,'8.0.38');
                assert.ok(info.storageEngines.includes('wiredTiger'));
            }
            result.push([method,info.bits,info.maxBsonObjectSize,info.versionArray.slice(0,2)]);
        }
        for (const showPrivileges of [false,true,1]) {
            const reply=await client.db('sample').command({connectionStatus:1,showPrivileges},{session});
            const auth={authenticatedUsers:[],authenticatedUserRoles:[]};
            if (showPrivileges) auth.authenticatedUserPrivileges=[];
            assert.deepEqual(reply,{authInfo:auth,ok:1});
            result.push(reply);
        }
        const request=requests.findLast(event=>event.name==='connectionStatus').command;
        assert.deepEqual(BSON.serialize(request.lsid),BSON.serialize(session.id));
        assert.equal(request.txnNumber,undefined);
        for (const [command,code] of [
            [{connectionStatus:1,showPrivileges:'bad'},14],
            [{connectionStatus:1,unknown:1},40415],
            [{connectionStatus:1,apiVersion:'1',apiStrict:true},323],
            [{buildInfo:1,apiVersion:'1',apiStrict:true},323],
            [{buildinfo:1,writeConcern:{w:1}},72],
        ]) {
            await assert.rejects(client.db('admin').command(command,{session}),error=>{
                assert.equal(error.code,code);
                result.push([error.code,error.codeName,error.message]);
                return true;
            });
        }
        session.startTransaction();
        await assert.rejects(client.db('admin').command({connectionStatus:1},{session}),error=>{
            assert.equal(error.code,263);
            result.push([error.code,error.codeName,error.message]);
            return true;
        });
        await session.abortTransaction();
    } finally {
        await session.endSession();
        await client.close();
    }
    results.push(result);
}
assert.deepEqual(results[0],results[1]);
console.log('Node build information, connection identities, privileges, aliases, sessions and diagnostic errors passed');
