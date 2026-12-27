import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true,
        retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('facet_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany(Array.from({length: 12}, (_, i) => ({_id: i, k: i % 3, v: i})));
        const grouped = await rows.aggregate([
            {$facet: {
                counts: [{$count: 'n'}],
                groups: [{$group: {_id: '$k', n: {$sum: 1}, sum: {$sum: '$v'}}}, {$sort: {_id: 1}}],
                buckets: [{$bucket: {groupBy: '$v', boundaries: [0, 6, 12]}}],
                first: [{$sort: {_id: 1}}, {$limit: 3}, {$project: {_id: 1}}],
            }},
        ], {batchSize: 1, allowDiskUse: true}).toArray();
        assert.deepEqual(grouped, [{
            counts: [{n: 12}],
            groups: [0, 1, 2].map(k => ({_id: k, n: 4, sum: 18 + 4 * k})),
            buckets: [{_id: 0, count: 6}, {_id: 6, count: 6}],
            first: [{_id: 0}, {_id: 1}, {_id: 2}],
        }]);
        const empty = await db.collection('missing').aggregate([
            {$facet: {rows: [], counts: [{$count: 'n'}]}},
        ], {batchSize: 1}).toArray();
        assert.deepEqual(empty, [{rows: [], counts: []}]);
        const bound = await rows.aggregate([
            {$match: {_id: 0}},
            {$lookup: {from: 'rows', let: {outer: '$v'}, pipeline: [
                {$facet: {counts: [{$count: 'n'}], bound: [
                    {$limit: 1}, {$project: {_id: 0, value: {$add: ['$$outer', '$$bias']}}},
                ]}},
            ], as: 'joined'}},
            {$project: {_id: 1, joined: 1}},
        ], {batchSize: 1, let: {bias: 7}}).toArray();
        assert.deepEqual(bound, [{_id: 0, joined: [{counts: [{n: 12}], bound: [{value: 7}]}]}]);
        observations.push({grouped, empty, bound});
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node facet branches, bucket composition, empty input and lookup bindings passed');
