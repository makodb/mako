# Manual command option evidence

Revision `6611347cfb031c4d05de047ba05cf58596073e17` covers 461 manual option cells,
460 distinct paths and 99 commands with option rows.
The reference audit has SHA-256 `a3507fcac6e8fd2fbb5706378c8006c86058c9fe2abcea023c043209f615a538`.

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
| **All** | 460 | 455/455 | 379/382 | 372/384 | 370/382 | 90/90 | 373/384 |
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
| `create` | 22 | 22/22 | 20/20 | 21/21 | 21/21 | 5/5 | 21/21 |
| `createIndexes` | 24 | 24/24 | 22/22 | 23/23 | 23/23 | 4/4 | 23/23 |
| `createRole` | 7 | 7/7 | 7/7 | 6/6 | 6/6 | 1/1 | 6/6 |
| `createSearchIndexes` | 12 | 12/12 | 12/12 | 4/4 | 4/4 | 0/0 | 4/4 |
| `createUser` | 10 | 10/10 | 10/10 | 9/9 | 9/9 | 0/0 | 9/9 |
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
| `getMore` | 4 | 4/4 | 4/4 | 3/3 | 3/3 | 0/0 | 3/3 |
| `getParameter` | 2 | 2/2 | 1/1 | 0/0 | 0/0 | 1/1 | 1/1 |
| `grantPrivilegesToRole` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 1/1 | 2/2 |
| `grantRolesToRole` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 1/1 | 2/2 |
| `grantRolesToUser` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 0/0 | 2/2 |
| `insert` | 6 | 6/6 | 3/3 | 5/5 | 5/5 | 1/1 | 5/5 |
| `killCursors` | 2 | 2/2 | 2/2 | 1/1 | 1/1 | 1/1 | 1/1 |
| `killOp` | 2 | 2/2 | 2/2 | 1/1 | 1/1 | 0/0 | 1/1 |
| `listCollections` | 4 | 4/4 | 2/2 | 3/3 | 3/3 | 0/0 | 3/3 |
| `listDatabases` | 4 | 4/4 | 2/2 | 3/3 | 3/3 | 0/0 | 3/3 |
| `listIndexes` | 2 | 2/2 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `logRotate` | 1 | 1/1 | 0/0 | 0/1 | 0/1 | 0/0 | 0/1 |
| `mapReduce` | 15 | 15/15 | 15/15 | 14/14 | 14/14 | 5/5 | 14/14 |
| `mergeAllChunksOnShard` | 2 | 2/2 | 2/2 | 2/2 | 2/2 | 0/0 | 2/2 |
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
| `shardCollection` | 8 | 8/8 | 8/8 | 8/8 | 8/8 | 1/1 | 8/8 |
| `shutdown` | 3 | 0/0 | 3/3 | 2/2 | 0/0 | 0/0 | 0/0 |
| `split` | 3 | 3/3 | 3/3 | 3/3 | 3/3 | 0/0 | 3/3 |
| `unshardCollection` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| `update` | 16 | 16/16 | 10/10 | 15/15 | 15/15 | 2/2 | 15/15 |
| `updateRole` | 7 | 7/7 | 7/7 | 6/6 | 6/6 | 1/1 | 6/6 |
| `updateSearchIndex` | 11 | 11/11 | 11/11 | 3/3 | 3/3 | 0/0 | 3/3 |
| `updateUser` | 10 | 10/10 | 10/10 | 9/9 | 9/9 | 2/2 | 9/9 |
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
| [`find.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/find.txt#L158) | object, string | — |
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
| [`setQuerySettings.settings.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/setQuerySettings.txt#L238) | object, string | — |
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
* [`validate.checkBSONConformance`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L128) invalidType in `all/standalone/diagnostic_type_validate_checkBSONConformance` at 4. Failed positions 4.
* [`validate.checkBSONConformance`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L128) typePair in `all/standalone/diagnostic_type_validate_checkBSONConformance` at 4 with control 5. Failed positions 4.
* [`validate.full`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L95) invalidType in `all/standalone/diagnostic_type_validate_full` at 4. Failed positions 4.
* [`validate.full`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L95) typePair in `all/standalone/diagnostic_type_validate_full` at 4 with control 5. Failed positions 4.
* [`validate.metadata`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L122) invalidType in `all/standalone/diagnostic_type_validate_metadata` at 4. Failed positions 4.
* [`validate.metadata`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L122) typePair in `all/standalone/diagnostic_type_validate_metadata` at 4 with control 5. Failed positions 4.
* [`validate.repair`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L116) invalidType in `all/standalone/diagnostic_type_validate_repair` at 4. Failed positions 4.
* [`validate.repair`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L116) typePair in `all/standalone/diagnostic_type_validate_repair` at 4 with control 5. Failed positions 4.
