import assert from 'node:assert/strict';
import { MongoClient, ServerApiVersion } from 'mongodb';

for (const address of JSON.parse(process.argv[2])) {
    for (const strict of [false, true]) {
        const client = new MongoClient(`mongodb://${address}`, {
            directConnection: true, retryWrites: false,
            serverApi: {version: ServerApiVersion.v1, strict},
        });
        const db = client.db('driver_explain_reads');
        try {
            await db.dropDatabase();
            const rows = db.collection('events');
            await rows.insertMany(Array.from({length: 12}, (_, _id) => ({_id, k: Math.floor(_id / 3)})));
            const name = await rows.createIndex({k: 1});
            const explain = async body => (await db.command({
                explain: body, verbosity: 'executionStats',
            })).executionStats;
            const accesses = async () => {
                const stats = await rows.aggregate([{$indexStats: {}}]).toArray();
                return stats.find(index => index.name === name).accesses.ops;
            };
            if (!strict) assert.equal(await accesses(), 0);
            const fast = await explain({count: 'events'});
            assert.equal(fast.executionStages.stage, 'RECORD_STORE_FAST_COUNT');
            assert.equal(fast.executionStages.nCounted, 12);
            assert.equal(fast.totalDocsExamined, 0);
            const count = await explain({count: 'events', query: {k: {$gte: 1}}, skip: 2, limit: 5});
            assert.equal(count.executionStages.inputStage.stage, 'COUNT_SCAN');
            assert.equal(count.executionStages.nCounted, 5);
            assert.equal(count.executionStages.nSkipped, 2);
            assert.equal(count.totalKeysExamined, 7);
            assert.equal(count.totalDocsExamined, 0);

            const query = {k: {$in: [1, 3]}};
            for (const [filter, n, keys] of [[{}, 4, 4], [query, 2, 3]]) {
                const stats = await explain({distinct: 'events', key: 'k', query: filter});
                assert.equal(stats.executionStages.stage, 'PROJECTION_COVERED');
                assert.equal(stats.executionStages.inputStage.stage, 'DISTINCT_SCAN');
                assert.equal(stats.executionStages.inputStage.indexName, name);
                assert.equal(stats.totalDocsExamined, 0);
                assert.equal(stats.totalKeysExamined, keys);
                assert.equal(stats.nReturned, n);
            }
            if (strict) {
                await assert.rejects(rows.distinct('k', query), {code: 323});
            } else {
                assert.equal(await accesses(), 0);
                assert.deepEqual(await rows.distinct('k', query), [1, 3]);
                assert.equal(await accesses(), 1);

                const trials = db.collection('trials');
                await trials.insertMany(Array.from({length: 32}, (_, _id) => ({_id, k: _id % 3, n: _id + 1})));
                await trials.createIndex({k: 1});
                await trials.createIndex({n: 1});
                const used = async () => {
                    const stats = await trials.aggregate([{$indexStats: {}}]).toArray();
                    return Object.fromEntries(stats.map(index => [index.name, index.accesses.ops]));
                };
                const pair = {k: 1, n: 2};
                const plan = await db.command({
                    explain: {distinct: 'trials', key: 'n', query: pair}, verbosity: 'allPlansExecution',
                });
                const [winner, rejected, both] = plan.executionStats.allPlansExecution;
                assert.equal(winner.executionStages.inputStage.indexName, 'n_1');
                assert.equal(rejected.executionStages.inputStage.indexName, 'k_1');
                assert.equal(both.executionStages.inputStage.stage, 'AND_SORTED');
                assert.equal(both.totalKeysExamined, 2);
                assert.equal(both.totalDocsExamined, 1);
                assert.deepEqual(await used(), {_id_: 0, k_1: 0, n_1: 0});
                assert.equal((await db.command({count: 'trials', query: pair})).n, 1);
                assert.deepEqual(await trials.distinct('n', pair), [2]);
                assert.deepEqual(await used(), {_id_: 0, k_1: 0, n_1: 2});
            }
        } finally {
            await db.dropDatabase();
            await client.close();
        }
    }
}
console.log('Node count and distinct plans, access accounting, and Stable API passed');
