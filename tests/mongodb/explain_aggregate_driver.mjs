import assert from 'node:assert/strict';
import { MongoClient, ServerApiVersion } from 'mongodb';

for (const address of JSON.parse(process.argv[2])) {
    for (const strict of [false, true]) {
        const client = new MongoClient(`mongodb://${address}`, {
            directConnection: true, retryWrites: false,
            serverApi: {version: ServerApiVersion.v1, strict},
        });
        const db = client.db('driver_explain_aggregate');
        try {
            await db.dropDatabase();
            const rows = db.collection('events');
            const sink = db.collection('sink');
            await rows.insertMany(Array.from({length: 24}, (_, _id) => ({
                _id, k: Math.floor(_id / 6), items: [_id, _id + 1],
            })));
            await sink.insertOne({_id: 'original'});
            const name = await rows.createIndex({k: 1});
            const used = async () => {
                const stats = await rows.aggregate([{$indexStats: {}}]).toArray();
                return stats.find(index => index.name === name).accesses.ops;
            };
            if (!strict) assert.equal(await used(), 0);
            const match = {$match: {k: 1}};
            const pipe = [match, {$skip: 2}, {$limit: 3}];
            const explained = await rows.aggregate(pipe).explain('executionStats');
            assert.equal(explained.queryPlanner.optimizedPipeline, true);
            assert.equal(explained.executionStats.totalKeysExamined, 5);
            assert.equal(explained.executionStats.totalDocsExamined, 3);
            assert.equal(explained.executionStats.nReturned, 3);
            assert.equal(explained.cursor, undefined);
            const inline = {aggregate: rows.collectionName, pipeline: pipe, explain: true};
            if (strict) {
                await assert.rejects(db.command(inline), {code: 323});
            } else {
                const response = await db.command(inline);
                assert.equal(response.executionStats, undefined);
                assert.equal(response.queryPlanner.winningPlan.stage, 'LIMIT');
            }
            const covered = await rows.aggregate([match, {$project: {k: 1, _id: 0}}]).explain('executionStats');
            assert.equal(covered.queryPlanner.winningPlan.stage, 'PROJECTION_COVERED');
            assert.equal(covered.executionStats.totalDocsExamined, 0);
            const trial = await rows.aggregate([match, {$sort: {_id: -1}}, {$limit: 2}])
                .explain('allPlansExecution');
            assert.equal(trial.queryPlanner.rejectedPlans.length, 1);
            assert.equal(trial.executionStats.allPlansExecution.length, 2);
            if (!strict) assert.equal(await used(), 0);
            const unwind = await rows.aggregate([match, {$unwind: '$items'}, {$limit: 3}])
                .explain('executionStats');
            assert.deepEqual(unwind.stages.map(stage => stage.nReturned), [2, 3, 3]);
            assert.equal(unwind.stages[0].$cursor.executionStats.nReturned, 6);
            for (const stage of [{$out: 'sink'}, {$merge: 'sink'}]) {
                const report = await rows.aggregate([match, stage]).explain('executionStats');
                assert.equal(report.stages.at(-1).nReturned, 0);
                assert.deepEqual(await sink.find().toArray(), [{_id: 'original'}]);
            }
            await assert.rejects(db.command({explain: {aggregate: 'events', pipeline: [], cursor: {},
                explain: false}}), {code: strict ? 323 : 9});
            if (!strict) {
                // Each residual pipeline opens a $cursor, even for queryPlanner.
                assert.equal(await used(), 3);
                await rows.aggregate([match, {$addFields: {z: 1}}]).explain('queryPlanner');
                assert.equal(await used(), 4);
                assert.deepEqual(await rows.aggregate([{$planCacheStats: {}}]).toArray(), []);
                assert.equal((await rows.aggregate(pipe).toArray()).length, 3);
                assert.equal(await used(), 5);
            }
        } finally {
            await db.dropDatabase();
            await client.close();
        }
    }
}
console.log('Node aggregation explain, trial counts, index use, dry runs and Stable API passed');
