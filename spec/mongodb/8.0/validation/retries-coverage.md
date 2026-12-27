# Manual command option evidence

Revision `2d6370acd0461749019bf7b212a6186ac49acce5` covers 461 manual option cells,
460 distinct paths and 99 commands with option rows.
The reference audit has SHA-256 `e0b99859ae406dad5d09e0ef556dd787f2407889b12506e7297263aaf1ccf610`.

Each fraction counts distinct paths with at least one matching witness
over paths with a scheduled witness. Every scheduled copy of that
witness must pass. An accepted request can ignore an option. A typed
field on an error can be unrelated to the error. An invalid type is a
deliberate type mismatch with a predicted rejection. A pair changes
only that path on one history and requires both a success and an error.
Type pairs change the type. Value pairs use two compatible values.
A path with both kinds counts once in the last column.

| Command | Paths | Accepted | Typed on error | Invalid type | Type pair | Value pair | Either pair |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **All** | 460 | 455/455 | 380/383 | 372/384 | 370/382 | 103/103 | 373/384 |
| `addShard` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| `addShardToZone` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 0/0 | 1/1 |
| `aggregate` | 12 | 12/12 | 10/10 | 11/11 | 11/11 | 6/6 | 11/11 |
| `appendOplogNote` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 0/0 | 1/1 |
| `autoCompact` | 2 | 2/2 | 2/2 | 2/2 | 2/2 | 1/1 | 2/2 |
| `balancerStart` | 1 | 1/1 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `balancerStop` | 1 | 1/1 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `bulkWrite` | 21 | 21/21 | 13/13 | 20/20 | 20/20 | 1/1 | 20/20 |
| `checkMetadataConsistency` | 4 | 4/4 | 4/4 | 4/4 | 4/4 | 1/1 | 4/4 |
| `clearJumboFlag` | 2 | 2/2 | 2/2 | 2/2 | 2/2 | 1/1 | 2/2 |
| `cloneCollectionAsCapped` | 4 | 4/4 | 4/4 | 3/3 | 3/3 | 1/1 | 3/3 |
| `collStats` | 1 | 1/1 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `compact` | 4 | 4/4 | 4/4 | 3/3 | 3/3 | 1/1 | 3/3 |
| `compactStructuredEncryptionData` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| `configureCollectionBalancing` | 4 | 4/4 | 4/4 | 4/4 | 4/4 | 0/0 | 4/4 |
| `configureQueryAnalyzer` | 2 | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| `connectionStatus` | 1 | 1/1 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `convertToCapped` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 1/1 | 2/2 |
| `count` | 8 | 8/8 | 3/3 | 7/7 | 7/7 | 0/0 | 7/7 |
| `create` | 22 | 22/22 | 20/20 | 21/21 | 21/21 | 9/9 | 21/21 |
| `createIndexes` | 24 | 24/24 | 22/22 | 23/23 | 23/23 | 4/4 | 23/23 |
| `createRole` | 7 | 7/7 | 7/7 | 6/6 | 6/6 | 2/2 | 6/6 |
| `createSearchIndexes` | 12 | 12/12 | 12/12 | 4/4 | 4/4 | 0/0 | 4/4 |
| `createUser` | 10 | 10/10 | 10/10 | 9/9 | 9/9 | 1/1 | 9/9 |
| `currentOp` | 4 | 4/4 | 1/2 | 0/2 | 0/2 | 1/1 | 1/3 |
| `dataSize` | 4 | 4/4 | 4/4 | 4/4 | 4/4 | 0/0 | 4/4 |
| `dbHash` | 2 | 2/2 | 1/2 | 1/2 | 1/2 | 0/0 | 1/2 |
| `dbStats` | 2 | 2/2 | 2/2 | 2/2 | 2/2 | 0/0 | 2/2 |
| `delete` | 10 | 10/10 | 5/5 | 9/9 | 9/9 | 2/2 | 9/9 |
| `distinct` | 7 | 7/7 | 4/4 | 6/6 | 6/6 | 2/2 | 6/6 |
| `drop` | 2 | 2/2 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `dropAllRolesFromDatabase` | 2 | 2/2 | 1/1 | 1/1 | 1/1 | 0/0 | 1/1 |
| `dropAllUsersFromDatabase` | 2 | 2/2 | 1/1 | 1/1 | 1/1 | 0/0 | 1/1 |
| `dropConnections` | 2 | 2/2 | 2/2 | 1/1 | 1/1 | 0/0 | 1/1 |
| `dropDatabase` | 2 | 2/2 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `dropIndexes` | 3 | 3/3 | 2/2 | 2/2 | 2/2 | 1/1 | 2/2 |
| `dropRole` | 2 | 2/2 | 2/2 | 1/1 | 1/1 | 0/0 | 1/1 |
| `dropSearchIndex` | 2 | 2/2 | 2/2 | 2/2 | 2/2 | 0/0 | 2/2 |
| `dropUser` | 2 | 2/2 | 2/2 | 1/1 | 1/1 | 0/0 | 1/1 |
| `enableSharding` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| `explain` | 2 | 2/2 | 2/2 | 1/1 | 1/1 | 1/1 | 1/1 |
| `find` | 22 | 22/22 | 17/17 | 21/21 | 21/21 | 7/7 | 21/21 |
| `findAndModify` | 15 | 15/15 | 10/10 | 14/14 | 14/14 | 3/3 | 14/14 |
| `fsync` | 3 | 3/3 | 2/3 | 0/2 | 0/2 | 0/0 | 0/2 |
| `getDefaultRWConcern` | 2 | 2/2 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `getMore` | 4 | 4/4 | 4/4 | 3/3 | 3/3 | 2/2 | 3/3 |
| `getParameter` | 2 | 2/2 | 1/1 | 0/0 | 0/0 | 1/1 | 1/1 |
| `grantPrivilegesToRole` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 1/1 | 2/2 |
| `grantRolesToRole` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 1/1 | 2/2 |
| `grantRolesToUser` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 1/1 | 2/2 |
| `insert` | 6 | 6/6 | 3/3 | 5/5 | 5/5 | 1/1 | 5/5 |
| `killCursors` | 2 | 2/2 | 2/2 | 1/1 | 1/1 | 1/1 | 1/1 |
| `killOp` | 2 | 2/2 | 2/2 | 1/1 | 1/1 | 0/0 | 1/1 |
| `listCollections` | 4 | 4/4 | 2/2 | 3/3 | 3/3 | 0/0 | 3/3 |
| `listDatabases` | 4 | 4/4 | 2/2 | 3/3 | 3/3 | 0/0 | 3/3 |
| `listIndexes` | 2 | 2/2 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `logRotate` | 1 | 1/1 | 0/0 | 0/1 | 0/1 | 0/0 | 0/1 |
| `mapReduce` | 15 | 15/15 | 15/15 | 14/14 | 14/14 | 5/5 | 14/14 |
| `mergeAllChunksOnShard` | 2 | 2/2 | 2/2 | 2/2 | 2/2 | 1/1 | 2/2 |
| `mergeChunks` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| `moveChunk` | 7 | 7/7 | 7/7 | 7/7 | 7/7 | 2/2 | 7/7 |
| `moveCollection` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| `moveRange` | 6 | 6/6 | 6/6 | 6/6 | 6/6 | 1/1 | 6/6 |
| `planCacheClear` | 5 | 5/5 | 5/5 | 4/4 | 4/4 | 1/1 | 4/4 |
| `planCacheClearFilters` | 5 | 5/5 | 5/5 | 4/4 | 4/4 | 1/1 | 4/4 |
| `planCacheListFilters` | 1 | 1/1 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 |
| `planCacheSetFilter` | 6 | 6/6 | 6/6 | 5/5 | 5/5 | 1/1 | 5/5 |
| `profile` | 3 | 3/3 | 1/1 | 3/3 | 3/3 | 1/1 | 3/3 |
| `refineCollectionShardKey` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| `removeShardFromZone` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| `renameCollection` | 4 | 4/4 | 4/4 | 3/3 | 3/3 | 1/1 | 3/3 |
| `replSetGetConfig` | 2 | 2/2 | 2/2 | 1/1 | 1/1 | 0/0 | 1/1 |
| `replSetReconfig` | 2 | 2/2 | 2/2 | 1/2 | 1/2 | 0/0 | 1/2 |
| `replSetResizeOplog` | 2 | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| `replSetStepDown` | 2 | 2/2 | 2/2 | 1/2 | 1/2 | 1/1 | 2/2 |
| `reshardCollection` | 7 | 7/7 | 7/7 | 7/7 | 7/7 | 0/0 | 7/7 |
| `revokePrivilegesFromRole` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 1/1 | 2/2 |
| `revokeRolesFromRole` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 1/1 | 2/2 |
| `revokeRolesFromUser` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 1/1 | 2/2 |
| `rolesInfo` | 4 | 4/4 | 1/1 | 3/3 | 3/3 | 0/0 | 3/3 |
| `rotateCertificates` | 1 | 1/1 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `setAllowMigrations` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 0/0 | 1/1 |
| `setAuditConfig` | 2 | 0/0 | 2/2 | 0/0 | 0/0 | 0/0 | 0/0 |
| `setDefaultRWConcern` | 4 | 4/4 | 4/4 | 3/3 | 3/3 | 2/2 | 3/3 |
| `setIndexCommitQuorum` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 1/1 | 2/2 |
| `setQuerySettings` | 7 | 7/7 | 7/7 | 6/6 | 6/6 | 2/2 | 6/6 |
| `setUserWriteBlockMode` | 2 | 2/2 | 2/2 | 2/2 | 2/2 | 1/1 | 2/2 |
| `shardCollection` | 8 | 8/8 | 8/8 | 8/8 | 8/8 | 2/2 | 8/8 |
| `shutdown` | 3 | 0/0 | 3/3 | 2/2 | 0/0 | 0/0 | 0/0 |
| `split` | 3 | 3/3 | 3/3 | 3/3 | 3/3 | 0/0 | 3/3 |
| `unshardCollection` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| `update` | 16 | 16/16 | 11/11 | 15/15 | 15/15 | 2/2 | 15/15 |
| `updateRole` | 7 | 7/7 | 7/7 | 6/6 | 6/6 | 2/2 | 6/6 |
| `updateSearchIndex` | 11 | 11/11 | 11/11 | 3/3 | 3/3 | 0/0 | 3/3 |
| `updateUser` | 10 | 10/10 | 10/10 | 9/9 | 9/9 | 3/3 | 9/9 |
| `updateZoneKeyRange` | 3 | 3/3 | 3/3 | 3/3 | 3/3 | 3/3 | 3/3 |
| `usersInfo` | 6 | 6/6 | 3/3 | 5/5 | 5/5 | 0/0 | 5/5 |
| `validate` | 5 | 5/5 | 5/5 | 1/5 | 1/5 | 0/0 | 1/5 |
| `validateDBMetadata` | 3 | 3/3 | 3/3 | 3/3 | 3/3 | 1/1 | 3/3 |

## Unrestricted comment types

Of 56 unrestricted paths, 56 have at least two scheduled BSON types and 56 have at least two with passing evidence.
Count the supplied literal type on an accepted envelope or a clean shutdown.
The types can occur in different histories. This does not establish an effect on logging.

| Option | Passing BSON types | Scheduled without a pass |
| --- | --- | --- |
| [`aggregate.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L187) | object, string | — |
| [`bulkWrite.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/bulkWrite.txt#L243) | object, string | — |
| [`cloneCollectionAsCapped.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/cloneCollectionAsCapped.txt#L85) | object, string | — |
| [`compact.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/compact.txt#L93) | array, object | — |
| [`convertToCapped.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/convertToCapped.txt#L80) | array, string | — |
| [`count.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/count.txt#L158) | object, string | — |
| [`create.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/create.txt#L362) | object, string | — |
| [`createIndexes.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/createIndexes.txt#L153) | object, string | — |
| [`createRole.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/createRole.txt#L106) | array, string | — |
| [`createUser.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/createUser.txt#L166) | array, string | — |
| [`currentOp.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/currentOp.txt#L95) | object, string | — |
| [`delete.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/delete.txt#L108) | array, int32, object, string | — |
| [`distinct.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/distinct.txt#L100) | object, string | — |
| [`drop.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/drop.txt#L77) | int32, object, string | — |
| [`dropAllRolesFromDatabase.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/dropAllRolesFromDatabase.txt#L80) | array, string | — |
| [`dropAllUsersFromDatabase.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/dropAllUsersFromDatabase.txt#L78) | array, string | — |
| [`dropConnections.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/dropConnections.txt#L66) | int32, object | — |
| [`dropDatabase.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/dropDatabase.txt#L85) | array, object, string | — |
| [`dropIndexes.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/dropIndexes.txt#L98) | object, string | — |
| [`dropRole.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/dropRole.txt#L73) | array, string | — |
| [`dropUser.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/dropUser.txt#L73) | array, string | — |
| [`explain.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/explain.txt#L104) | object, string | — |
| [`find.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/find.txt#L158) | array, binData, bool, date, dbPointer, decimal, double, int32, int64, javascript, javascriptWithScope, maxKey, minKey, null, object, objectId, regex, string, symbol, timestamp, undefined | — |
| [`findAndModify.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/findAndModify.txt#L214) | object, string | — |
| [`fsync.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/fsync.txt#L105) | object, string | — |
| [`getDefaultRWConcern.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/getDefaultRWConcern.txt#L87) | array, string | — |
| [`getMore.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/getMore.txt#L127) | object, string | — |
| [`getParameter.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/getParameter.txt#L108) | object, string | — |
| [`grantPrivilegesToRole.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/grantPrivilegesToRole.txt#L83) | array, string | — |
| [`grantRolesToRole.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/grantRolesToRole.txt#L67) | array, string | — |
| [`grantRolesToUser.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/grantRolesToUser.txt#L76) | array, string | — |
| [`insert.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/insert.txt#L115) | object, string | — |
| [`killCursors.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/killCursors.txt#L84) | array, object | — |
| [`killOp.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/killOp.txt#L74) | object, string | — |
| [`listCollections.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/listCollections.txt#L111) | object, string | — |
| [`listDatabases.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/listDatabases.txt#L95) | object, string | — |
| [`listIndexes.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/listIndexes.txt#L76) | object, string | — |
| [`mapReduce.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/mapReduce.txt#L263) | object, string | — |
| [`planCacheClear.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/planCacheClear.txt#L90) | array, int32 | — |
| [`planCacheClearFilters.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/planCacheClearFilters.txt#L107) | array, string | — |
| [`planCacheListFilters.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/planCacheListFilters.txt#L75) | object, string | — |
| [`planCacheSetFilter.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/planCacheSetFilter.txt#L126) | object, string | — |
| [`renameCollection.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/renameCollection.txt#L102) | int32, object, string | — |
| [`replSetGetConfig.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/replSetGetConfig.txt#L87) | array, object | — |
| [`revokePrivilegesFromRole.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/revokePrivilegesFromRole.txt#L86) | array, string | — |
| [`revokeRolesFromRole.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/revokeRolesFromRole.txt#L81) | array, string | — |
| [`revokeRolesFromUser.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/revokeRolesFromUser.txt#L80) | array, string | — |
| [`rolesInfo.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/rolesInfo.txt#L96) | object, string | — |
| [`setDefaultRWConcern.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/setDefaultRWConcern.txt#L141) | object, string | — |
| [`setIndexCommitQuorum.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/setIndexCommitQuorum.txt#L120) | array, string | — |
| [`setQuerySettings.settings.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/setQuerySettings.txt#L238) | array, binData, bool, date, dbPointer, decimal, double, int32, int64, javascript, javascriptWithScope, maxKey, minKey, null, object, objectId, regex, string, symbol, timestamp, undefined | — |
| [`shutdown.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/shutdown.txt#L92) | object, string | — |
| [`update.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/update.txt#L133) | array, object, string | — |
| [`updateRole.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/updateRole.txt#L127) | array, string | — |
| [`updateUser.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/updateUser.txt#L168) | array, string | — |
| [`usersInfo.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/usersInfo.txt#L112) | binData, object | — |

## Clean process exits

A clean shutdown requires a closed stream and exit status zero.
The ordinary acceptance and pair columns exclude these controls.

* [`shutdown.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/shutdown.txt#L92) with 4/4 clean exits and 0/0 type pairs.
* [`shutdown.force`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/shutdown.txt#L67) with 4/4 clean exits and 1/1 type pairs.
* [`shutdown.timeoutSecs`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/shutdown.txt#L80) with 4/4 clean exits and 1/1 type pairs.

## Search definition forwarding

Of 16 paths with a mistyped field in the service request,
16 matched the forwarding and error propagation checks.
Both that check and its control passed on 16 of
16 paths. The scripted service supplies the error.
The local rejection and pair columns above exclude those service errors.
Hosted validation remains untested.

* [`createSearchIndexes.indexes[].definition.analyzer`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L34) with 1/1 passing pairs.
* [`createSearchIndexes.indexes[].definition.analyzers`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L82) with 1/1 passing pairs.
* [`createSearchIndexes.indexes[].definition.mappings`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L56) with 1/1 passing pairs.
* [`createSearchIndexes.indexes[].definition.mappings.dynamic`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L61) with 1/1 passing pairs.
* [`createSearchIndexes.indexes[].definition.mappings.fields`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L74) with 1/1 passing pairs.
* [`createSearchIndexes.indexes[].definition.searchAnalyzer`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L43) with 1/1 passing pairs.
* [`createSearchIndexes.indexes[].definition.storedSource`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L87) with 1/1 passing pairs.
* [`createSearchIndexes.indexes[].definition.synonyms`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L107) with 1/1 passing pairs.
* [`updateSearchIndex.definition.analyzer`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L34) with 2/2 passing pairs.
* [`updateSearchIndex.definition.analyzers`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L82) with 2/2 passing pairs.
* [`updateSearchIndex.definition.mappings`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L56) with 2/2 passing pairs.
* [`updateSearchIndex.definition.mappings.dynamic`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L61) with 2/2 passing pairs.
* [`updateSearchIndex.definition.mappings.fields`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L74) with 2/2 passing pairs.
* [`updateSearchIndex.definition.searchAnalyzer`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L43) with 2/2 passing pairs.
* [`updateSearchIndex.definition.storedSource`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L87) with 2/2 passing pairs.
* [`updateSearchIndex.definition.synonyms`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L107) with 2/2 passing pairs.

## Paths without a matched positive request

This count excludes clean process exits. A path tested only on an
error also receives no positive credit.

* [`setAuditConfig.auditAuthorizationSuccess`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/setAuditConfig.txt#L80)
* [`setAuditConfig.filter`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/setAuditConfig.txt#L76)
* [`shutdown.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/shutdown.txt#L92)
* [`shutdown.force`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/shutdown.txt#L67)
* [`shutdown.timeoutSecs`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/shutdown.txt#L80)

## Uncredited rejections and pairs

Each line identifies the failed steps in one planned witness. A missed
control can affect several pairs. Other successful attempts remain in
the table. The JSON lookup also lists uncredited ordinary requests.

* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_w_dateFromString` at 11 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_w_dateFromString` at 12 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_w_dateFromString` at 13 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_w_dateFromString` at 14 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_w_dateFromString` at 15 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_w_dateFromString` at 16 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_w_dateFromString` at 17 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_w_dateFromString` at 18 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_w_dateFromString` at 19 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_w_dateFromString` at 20 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_w_dateFromString` at 21 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_w_dateFromString` at 22 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_w_dateFromString` at 23 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_w_dateFromString` at 24 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_w_dateFromString` at 25 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_field_w_dateFromString` at 11 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_field_w_dateFromString` at 12 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_field_w_dateFromString` at 13 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_field_w_dateFromString` at 14 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_field_w_dateFromString` at 15 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_field_w_dateFromString` at 16 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_field_w_dateFromString` at 17 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_field_w_dateFromString` at 18 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_field_w_dateFromString` at 19 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_field_w_dateFromString` at 20 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_field_w_dateFromString` at 21 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_field_w_dateFromString` at 22 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_field_w_dateFromString` at 23 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_field_w_dateFromString` at 24 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-zone_argument_field_w_dateFromString` at 25 with control 26. Failed positions 26.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-date_directives_w_incomplete_literal` at 20 with control 13. Failed positions 13.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-date_directives_w_incomplete_literal` at 21 with control 13. Failed positions 13.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-date_directives_w_incomplete_literal` at 22 with control 13. Failed positions 13.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-date_directives_w_incomplete_literal` at 23 with control 13. Failed positions 13.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-date_directives_w_incomplete_literal` at 20 with control 15. Failed positions 15.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-date_directives_w_incomplete_literal` at 21 with control 15. Failed positions 15.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-date_directives_w_incomplete_literal` at 22 with control 15. Failed positions 15.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-date_directives_w_incomplete_literal` at 23 with control 15. Failed positions 15.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-date_directives_w_incomplete_field` at 20 with control 13. Failed positions 13.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-date_directives_w_incomplete_field` at 21 with control 13. Failed positions 13.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-date_directives_w_incomplete_field` at 22 with control 13. Failed positions 13.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-date_directives_w_incomplete_field` at 23 with control 13. Failed positions 13.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-date_directives_w_incomplete_field` at 20 with control 15. Failed positions 15.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-date_directives_w_incomplete_field` at 21 with control 15. Failed positions 15.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-date_directives_w_incomplete_field` at 22 with control 15. Failed positions 15.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/aggregate-date_directives_w_incomplete_field` at 23 with control 15. Failed positions 15.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/constraint_expression_dateFromString_zone` at 3 with control 2. Failed positions 3.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/constraint_expression_dateFromString_zero` at 3 with control 2. Failed positions 3.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/constraint_expression_dateFromString_digits_year` at 3 with control 2. Failed positions 3.
* [`currentOp.$all`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/currentOp.txt#L83) invalidType in `all/standalone/locks_option_all` at 2. Failed positions 2.
* [`currentOp.$all`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/currentOp.txt#L83) typePair in `all/standalone/locks_option_all` at 2 with control 1. Failed positions 2.
* [`currentOp.$ownOps`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/currentOp.txt#L74) invalidType in `all/standalone/locks_option_ownOps` at 2. Failed positions 2.
* [`currentOp.$ownOps`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/currentOp.txt#L74) typePair in `all/standalone/locks_option_ownOps` at 2 with control 1. Failed positions 2.
* [`dbHash.collections`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/dbHash.txt#L74) invalidType in `all/standalone/diagnostic_type_dbHash_collections` at 6. Failed positions 6.
* [`dbHash.collections`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/dbHash.txt#L74) typePair in `all/standalone/diagnostic_type_dbHash_collections` at 6 with control 7. Failed positions 6.
* [`delete.deletes[].limit`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/delete.txt#L174) invalidType in `all/standalone/write_type_delete_deletes_limit` at 2. Failed positions 2.
* [`delete.deletes[].limit`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/delete.txt#L174) typePair in `all/standalone/write_type_delete_deletes_limit` at 2 with control 4. Failed positions 2, 4.
* [`find.projection`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/find.txt#L108) valuePair in `all/standalone/constraint_find_expression_dateFromString_zone` at 3 with control 2. Failed positions 3.
* [`find.projection`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/find.txt#L108) valuePair in `all/standalone/constraint_find_expression_dateFromString_zero` at 3 with control 2. Failed positions 3.
* [`find.projection`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/find.txt#L108) valuePair in `all/standalone/constraint_find_expression_dateFromString_digits_year` at 3 with control 2. Failed positions 3.
* [`fsync.fsyncLockAcquisitionTimeoutMillis`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/fsync.txt#L89) invalidType in `all/standalone/locks_option_fsyncLockAcquisitionTimeoutMillis` at 6. Failed positions 6.
* [`fsync.fsyncLockAcquisitionTimeoutMillis`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/fsync.txt#L89) invalidType in `all/standalone/locks_type_field_int` at 2. Failed positions 2.
* [`fsync.fsyncLockAcquisitionTimeoutMillis`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/fsync.txt#L89) typePair in `all/standalone/locks_option_fsyncLockAcquisitionTimeoutMillis` at 6 with control 2. Failed positions 6.
* [`fsync.lock`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/fsync.txt#L99) invalidType in `all/standalone/locks_option_lock` at 6. Failed positions 6.
* [`fsync.lock`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/fsync.txt#L99) typePair in `all/standalone/locks_option_lock` at 6 with control 2. Failed positions 6.
* [`logRotate.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/logRotate.txt#L72) invalidType in `all/log-reopen/rotation_type_log` at 7. Failed positions 7.
* [`logRotate.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/logRotate.txt#L72) typePair in `all/log-reopen/rotation_type_log` at 7 with control 4. Failed positions 7.
* [`replSetReconfig.force`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/replSetReconfig.txt#L66) invalidType in `all/replica/admin_type_config_force` at 3. Failed positions 3.
* [`replSetReconfig.force`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/replSetReconfig.txt#L66) typePair in `all/replica/admin_type_config_force` at 3 with control 5. Failed positions 3, 5.
* [`replSetStepDown.force`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/replSetStepDown.txt#L88) invalidType in `all/replica/operation_type_stepdown_force` at 4. Failed positions 4.
* [`replSetStepDown.force`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/replSetStepDown.txt#L88) typePair in `all/replica/operation_type_stepdown_force` at 4 with control 6. Failed positions 4, 6.
* [`replSetStepDown.force`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/replSetStepDown.txt#L88) valuePair in `all/replica/operation_type_stepdown_force` at 2 with control 6. Failed positions 6.
* [`revokeRolesFromRole.roles`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/revokeRolesFromRole.txt#L73) valuePair in `all/standalone/role_members_revokeRolesFromRole` at 11 with control 17. Failed positions 11.
* [`revokeRolesFromRole.roles`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/revokeRolesFromRole.txt#L73) valuePair in `all/standalone/role_members_revokeRolesFromRole` at 13 with control 17. Failed positions 13.
* [`validate.checkBSONConformance`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L128) invalidType in `all/standalone/diagnostic_type_validate_checkBSONConformance` at 4. Failed positions 4.
* [`validate.checkBSONConformance`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L128) typePair in `all/standalone/diagnostic_type_validate_checkBSONConformance` at 4 with control 5. Failed positions 4.
* [`validate.full`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L95) invalidType in `all/standalone/diagnostic_type_validate_full` at 4. Failed positions 4.
* [`validate.full`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L95) typePair in `all/standalone/diagnostic_type_validate_full` at 4 with control 5. Failed positions 4.
* [`validate.metadata`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L122) invalidType in `all/standalone/diagnostic_type_validate_metadata` at 4. Failed positions 4.
* [`validate.metadata`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L122) typePair in `all/standalone/diagnostic_type_validate_metadata` at 4 with control 5. Failed positions 4.
* [`validate.repair`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L116) invalidType in `all/standalone/diagnostic_type_validate_repair` at 4. Failed positions 4.
* [`validate.repair`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L116) typePair in `all/standalone/diagnostic_type_validate_repair` at 4 with control 5. Failed positions 4.

## Release input declarations

Of 748 paths, 739 have a planned rejection. At least one rejection passed on 734 paths and all scheduled rejections passed on 731.
There are 1608 passing occurrences among 1617 outside values with required errors. A request can contain several such values.

A single-field control exists for 707 paths. Both requests passed on 701 paths. The two commands use the same history, endpoint and framing. Except for the field under test the two requests must agree. A pair establishes an observed contrast. It cannot rule out changes in server state.

For 6 fields with no type restriction, 126 of 126 field and tag combinations passed. 2 paths are ignored by their declaration. 1 have a competing prediction and no primary rejection. The independent checks have their own verdicts.

### Paths missing a passing single-field pair

| Command | No planned pair | Pair without a pass | No passing rejection |
|---|---|---|---|
| `*` | — | — | `$configServerState`, `$oplogQueryData`, `allowImplicitCollectionCreation`, `expectPrefix`, `tracking_info` |
| `aggregate` | `$_externalDataSources`, `$_externalDataSources[].collName`, `$_externalDataSources[].dataSources`, `$_externalDataSources[].dataSources[].fileType`, `$_externalDataSources[].dataSources[].storageType`, `$_externalDataSources[].dataSources[].url` | — | — |
| `applyOps` | `count`, `partialTxn`, `preCondition`, `prepare` | — | — |
| `create` | `encryptedFields.eccCollection`, `temp` | — | — |
| `endSessions` | `endSessions[].txnNumber`, `endSessions[].txnUUID` | — | — |
| `hello` | — | `client` | — |
| `killAllSessionsByPattern` | `killAllSessionsByPattern[].lsid.txnNumber`, `killAllSessionsByPattern[].lsid.txnUUID` | — | — |
| `killSessions` | `killSessions[].txnNumber`, `killSessions[].txnUUID` | — | — |
| `moveCollection` | `oplogBatchApplierTaskCount` | — | — |
| `reshardCollection` | `_presetReshardedChunks`, `_presetReshardedChunks[].max`, `_presetReshardedChunks[].min`, `_presetReshardedChunks[].recipientShardId`, `collectionUUID`, `reshardingUUID`, `shardDistribution`, `shardDistribution[].max`, `shardDistribution[].min`, `shardDistribution[].shard`, `zones[].max`, `zones[].min`, `zones[].zone` | — | — |

### Separately scheduled controls

Of 20 paths with a writer or an overlapping operation, 20 passed in a complete history. These cover 20 paths without a passing synchronous pair above.
A feed supplies a private stream only to the valid request. An overlapping command starts on a second connection after the rejection and before the intervening reads or writes. Each changes just the named request field. Credit requires every primary step in the history to pass.

| Command | Path | Schedule | History | Error | Submit | Reply | All passed |
|---|---|---|---|---:|---:|---:|---|
| `aggregate` | `$_externalDataSources` | feed | `typed_query_externalDataSources` | 1 | 2 | 2 | yes |
| `aggregate` | `$_externalDataSources[].collName` | feed | `typed_query_collName` | 1 | 2 | 2 | yes |
| `aggregate` | `$_externalDataSources[].dataSources` | feed | `typed_query_dataSources` | 1 | 2 | 2 | yes |
| `aggregate` | `$_externalDataSources[].dataSources[].fileType` | feed | `typed_query_fileType` | 1 | 2 | 2 | yes |
| `aggregate` | `$_externalDataSources[].dataSources[].storageType` | feed | `typed_query_storageType` | 1 | 2 | 2 | yes |
| `aggregate` | `$_externalDataSources[].dataSources[].url` | feed | `typed_query_url` | 1 | 2 | 2 | yes |
| `moveCollection` | `oplogBatchApplierTaskCount` | overlap | `move_complete_tasks` | 12 | 28 | 32 | yes |
| `moveCollection` | `oplogBatchApplierTaskCount` | overlap | `move_complete_tasks` | 17 | 28 | 32 | yes |
| `moveCollection` | `oplogBatchApplierTaskCount` | overlap | `move_complete_tasks` | 22 | 28 | 32 | yes |
| `reshardCollection` | `_presetReshardedChunks` | overlap | `place_refine_replacement_preset` | 7 | 31 | 34 | yes |
| `reshardCollection` | `_presetReshardedChunks[].max` | overlap | `place_refine_replacement_preset` | 19 | 31 | 34 | yes |
| `reshardCollection` | `_presetReshardedChunks[].min` | overlap | `place_refine_replacement_preset` | 13 | 31 | 34 | yes |
| `reshardCollection` | `_presetReshardedChunks[].recipientShardId` | overlap | `place_refine_replacement_preset` | 25 | 31 | 34 | yes |
| `reshardCollection` | `collectionUUID` | overlap | `place_refine_replacement_interval` | 7 | 43 | 46 | yes |
| `reshardCollection` | `reshardingUUID` | overlap | `place_refine_replacement_interval` | 13 | 43 | 46 | yes |
| `reshardCollection` | `shardDistribution` | overlap | `place_refine_replacement_interval` | 19 | 43 | 46 | yes |
| `reshardCollection` | `shardDistribution[].max` | overlap | `place_refine_replacement_interval` | 31 | 43 | 46 | yes |
| `reshardCollection` | `shardDistribution[].min` | overlap | `place_refine_replacement_interval` | 25 | 43 | 46 | yes |
| `reshardCollection` | `shardDistribution[].shard` | overlap | `place_refine_replacement_interval` | 37 | 43 | 46 | yes |
| `reshardCollection` | `zones[].max` | overlap | `place_refine_replacement_zone` | 20 | 26 | 29 | yes |
| `reshardCollection` | `zones[].min` | overlap | `place_refine_replacement_zone` | 14 | 26 | 29 | yes |
| `reshardCollection` | `zones[].zone` | overlap | `place_refine_replacement_zone` | 8 | 26 | 29 | yes |

### Fields excluded from ordinary requests

Of 12 restricted paths, 12 passed a complete history with rejection of both malformed and correctly typed arguments, then success after omission. Each history checks intervening state. For a numbered child session, removing both the number and UUID restores its parent. These paths have no positive credit for the supplied field.

| Command | Field | Reason | History | Malformed | Typed | Omitted | All passed |
|---|---|---|---|---:|---:|---:|---|
| `applyOps` | `count` | transaction-metadata | `replay_typed_count` | 2 | 4 | 6 | yes |
| `applyOps` | `partialTxn` | transaction-metadata | `replay_typed_partialTxn` | 2 | 4 | 6 | yes |
| `applyOps` | `preCondition` | removed | `typed_storage_preCondition` | 2 | 4 | 6 | yes |
| `applyOps` | `prepare` | transaction-metadata | `replay_typed_prepare` | 2 | 4 | 6 | yes |
| `create` | `encryptedFields.eccCollection` | retired-cache | `typed_schema_w_create_encryptedFields_eccCollection` | 1 | 6 | 11 | yes |
| `create` | `temp` | internal-create | `decl_reject_temp` | 1 | 3, 5 | 7 | yes |
| `endSessions` | `endSessions[].txnNumber` | parent-required | `typed_session_endSessions_txnNumber` | 4 | 6 | 8 | yes |
| `endSessions` | `endSessions[].txnUUID` | parent-required | `typed_session_endSessions_txnUUID` | 4 | 6 | 8 | yes |
| `killAllSessionsByPattern` | `killAllSessionsByPattern[].lsid.txnNumber` | parent-required | `typed_session_killAllSessionsByPattern_lsid_txnNumber` | 4 | 6 | 8 | yes |
| `killAllSessionsByPattern` | `killAllSessionsByPattern[].lsid.txnUUID` | parent-required | `typed_session_killAllSessionsByPattern_lsid_txnUUID` | 4 | 6 | 8 | yes |
| `killSessions` | `killSessions[].txnNumber` | parent-required | `typed_session_killSessions_txnNumber` | 4 | 6 | 8 | yes |
| `killSessions` | `killSessions[].txnUUID` | parent-required | `typed_session_killSessions_txnUUID` | 4 | 6 | 8 | yes |

### Other boundaries

* `*.$audit`  Competing declaration.
* `*.$db`  Ignored by the declaration.
* `*.$replData`  All 21 types passed.
* `*.comment`  All 21 types passed.
* `aggregate.querySettings.comment`  All 21 types passed.
* `count.fields`  Ignored by the declaration.
* `distinct.querySettings.comment`  All 21 types passed.
* `find.querySettings.comment`  All 21 types passed.
* `setQuerySettings.settings.comment`  All 21 types passed.
