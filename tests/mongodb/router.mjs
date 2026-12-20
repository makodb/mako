import assert from 'node:assert/strict';
import {MongoClient} from 'mongodb';

const [address, cycle] = process.argv.slice(2);
const client = new MongoClient(`mongodb://${address}/`, {
    serverSelectionTimeoutMS: 20000, monitorCommands: true,
});
let topology;
const retryable = [];
client.on('topologyDescriptionChanged', event => { topology = event.newDescription.type; });
client.on('commandStarted', event => {
    if (['insert', 'update', 'delete'].includes(event.commandName)) {
        retryable.push([event.commandName, event.command.txnNumber != null]);
    }
});

try {
    await client.connect();
    const admin = client.db('admin');
    const hello = await admin.command({hello: 1});
    assert.equal(hello.msg, 'isdbgrid');
    assert.equal(hello.setName, undefined);
    assert.equal(topology, 'Sharded');
    const {shards} = await admin.command({listShards: 1});
    assert.deepEqual(shards.map(s => s._id), ['config']);
    const rows = client.db('shop').collection('node');
    if (cycle === 'first') {
        await admin.command({enableSharding: 'shop', primaryShard: 'config'});
        await rows.insertOne({_id: 1, visits: 0});
        await rows.createIndex({visits: 1});
        await admin.command({shardCollection: 'shop.node', key: {visits: 1}});
    }
    const version = await admin.command({getShardVersion: 'shop.node', fullMetadata: true});
    assert.equal(version.chunks.length, 1);
    assert.equal(version.version.getHighBits(), 1);
    assert.equal(version.version.getLowBits(), 0);
    await rows.updateOne({_id: 1}, {$inc: {visits: 1}});
    const actual = await rows.find({}).sort({_id: 1}).toArray();
    assert.deepEqual(actual, [{_id: 1, visits: cycle === 'first' ? 1 : 2}]);
    assert.ok(retryable.length && retryable.every(([, numbered]) => numbered));
    console.log(JSON.stringify({topology, retryable, actual}));
} finally {
    await client.close();
}
