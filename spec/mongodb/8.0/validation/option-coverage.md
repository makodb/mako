# Manual command option evidence

Revision `88f61e67feee15703125ec51b6c8dcdeed9ec04d` covers 461 manual option cells,
460 distinct paths and 99 commands with option rows.
The reference audit has SHA-256 `3485aa3b7f12865e07d73e74e9b5b55700c887e688a6c844b795d7a315dc255f`.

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
| **All** | 460 | 455/455 | 315/316 | 178/179 | 168/168 | 53/53 | 193/193 |
| `addShard` | 1 | 1/1 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 |
| `addShardToZone` | 1 | 1/1 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 |
| `aggregate` | 12 | 12/12 | 10/10 | 11/11 | 11/11 | 6/6 | 11/11 |
| `appendOplogNote` | 1 | 1/1 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 |
| `autoCompact` | 2 | 2/2 | 2/2 | 0/0 | 0/0 | 1/1 | 1/1 |
| `balancerStart` | 1 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 | 0/0 |
| `balancerStop` | 1 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 | 0/0 |
| `bulkWrite` | 21 | 21/21 | 11/11 | 20/20 | 20/20 | 0/0 | 20/20 |
| `checkMetadataConsistency` | 4 | 4/4 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 |
| `clearJumboFlag` | 2 | 2/2 | 2/2 | 0/0 | 0/0 | 1/1 | 1/1 |
| `cloneCollectionAsCapped` | 4 | 4/4 | 4/4 | 0/0 | 0/0 | 1/1 | 1/1 |
| `collStats` | 1 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 | 0/0 |
| `compact` | 4 | 4/4 | 4/4 | 0/0 | 0/0 | 1/1 | 1/1 |
| `compactStructuredEncryptionData` | 1 | 1/1 | 1/1 | 0/0 | 0/0 | 1/1 | 1/1 |
| `configureCollectionBalancing` | 4 | 4/4 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 |
| `configureQueryAnalyzer` | 2 | 2/2 | 2/2 | 0/0 | 0/0 | 2/2 | 2/2 |
| `connectionStatus` | 1 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 | 0/0 |
| `convertToCapped` | 3 | 3/3 | 3/3 | 0/0 | 0/0 | 0/0 | 0/0 |
| `count` | 8 | 8/8 | 3/3 | 7/7 | 7/7 | 0/0 | 7/7 |
| `create` | 22 | 22/22 | 19/19 | 21/21 | 21/21 | 1/1 | 21/21 |
| `createIndexes` | 24 | 24/24 | 22/22 | 23/23 | 23/23 | 4/4 | 23/23 |
| `createRole` | 7 | 7/7 | 5/5 | 0/0 | 0/0 | 1/1 | 1/1 |
| `createSearchIndexes` | 12 | 12/12 | 12/12 | 0/0 | 0/0 | 0/0 | 0/0 |
| `createUser` | 10 | 10/10 | 5/5 | 0/0 | 0/0 | 0/0 | 0/0 |
| `currentOp` | 4 | 4/4 | 0/0 | 0/0 | 0/0 | 0/0 | 0/0 |
| `dataSize` | 4 | 4/4 | 4/4 | 2/2 | 0/0 | 0/0 | 0/0 |
| `dbHash` | 2 | 2/2 | 0/0 | 0/0 | 0/0 | 0/0 | 0/0 |
| `dbStats` | 2 | 2/2 | 0/0 | 0/0 | 0/0 | 0/0 | 0/0 |
| `delete` | 10 | 10/10 | 4/4 | 9/9 | 9/9 | 1/1 | 9/9 |
| `distinct` | 7 | 7/7 | 4/4 | 6/6 | 6/6 | 2/2 | 6/6 |
| `drop` | 2 | 2/2 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `dropAllRolesFromDatabase` | 2 | 2/2 | 0/0 | 0/0 | 0/0 | 0/0 | 0/0 |
| `dropAllUsersFromDatabase` | 2 | 2/2 | 0/0 | 0/0 | 0/0 | 0/0 | 0/0 |
| `dropConnections` | 2 | 2/2 | 2/2 | 1/1 | 0/0 | 0/0 | 0/0 |
| `dropDatabase` | 2 | 2/2 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `dropIndexes` | 3 | 3/3 | 1/1 | 2/2 | 2/2 | 1/1 | 2/2 |
| `dropRole` | 2 | 2/2 | 2/2 | 0/0 | 0/0 | 0/0 | 0/0 |
| `dropSearchIndex` | 2 | 2/2 | 2/2 | 0/0 | 0/0 | 0/0 | 0/0 |
| `dropUser` | 2 | 2/2 | 2/2 | 0/0 | 0/0 | 0/0 | 0/0 |
| `enableSharding` | 1 | 1/1 | 1/1 | 0/0 | 0/0 | 1/1 | 1/1 |
| `explain` | 2 | 2/2 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 |
| `find` | 22 | 22/22 | 16/16 | 21/21 | 21/21 | 6/6 | 21/21 |
| `findAndModify` | 15 | 15/15 | 9/9 | 14/14 | 14/14 | 3/3 | 14/14 |
| `fsync` | 3 | 3/3 | 2/3 | 0/1 | 0/0 | 0/0 | 0/0 |
| `getDefaultRWConcern` | 2 | 2/2 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `getMore` | 4 | 4/4 | 3/3 | 0/0 | 0/0 | 0/0 | 0/0 |
| `getParameter` | 2 | 2/2 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 |
| `grantPrivilegesToRole` | 3 | 3/3 | 3/3 | 0/0 | 0/0 | 0/0 | 0/0 |
| `grantRolesToRole` | 3 | 3/3 | 3/3 | 0/0 | 0/0 | 1/1 | 1/1 |
| `grantRolesToUser` | 3 | 3/3 | 3/3 | 0/0 | 0/0 | 0/0 | 0/0 |
| `insert` | 6 | 6/6 | 3/3 | 5/5 | 5/5 | 1/1 | 5/5 |
| `killCursors` | 2 | 2/2 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 |
| `killOp` | 2 | 2/2 | 2/2 | 0/0 | 0/0 | 0/0 | 0/0 |
| `listCollections` | 4 | 4/4 | 2/2 | 3/3 | 3/3 | 0/0 | 3/3 |
| `listDatabases` | 4 | 4/4 | 2/2 | 3/3 | 3/3 | 0/0 | 3/3 |
| `listIndexes` | 2 | 2/2 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `logRotate` | 1 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 | 0/0 |
| `mapReduce` | 15 | 15/15 | 6/6 | 3/3 | 0/0 | 2/2 | 2/2 |
| `mergeAllChunksOnShard` | 2 | 2/2 | 2/2 | 0/0 | 0/0 | 0/0 | 0/0 |
| `mergeChunks` | 1 | 1/1 | 1/1 | 0/0 | 0/0 | 1/1 | 1/1 |
| `moveChunk` | 7 | 7/7 | 7/7 | 0/0 | 0/0 | 2/2 | 2/2 |
| `moveCollection` | 1 | 1/1 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 |
| `moveRange` | 6 | 6/6 | 6/6 | 0/0 | 0/0 | 0/0 | 0/0 |
| `planCacheClear` | 5 | 5/5 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 |
| `planCacheClearFilters` | 5 | 5/5 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 |
| `planCacheListFilters` | 1 | 1/1 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 |
| `planCacheSetFilter` | 6 | 6/6 | 3/3 | 0/0 | 0/0 | 0/0 | 0/0 |
| `profile` | 3 | 3/3 | 1/1 | 1/1 | 1/1 | 0/0 | 1/1 |
| `refineCollectionShardKey` | 1 | 1/1 | 1/1 | 0/0 | 0/0 | 1/1 | 1/1 |
| `removeShardFromZone` | 1 | 1/1 | 1/1 | 0/0 | 0/0 | 1/1 | 1/1 |
| `renameCollection` | 4 | 4/4 | 4/4 | 3/3 | 3/3 | 1/1 | 3/3 |
| `replSetGetConfig` | 2 | 2/2 | 2/2 | 0/0 | 0/0 | 0/0 | 0/0 |
| `replSetReconfig` | 2 | 2/2 | 2/2 | 0/0 | 0/0 | 0/0 | 0/0 |
| `replSetResizeOplog` | 2 | 2/2 | 2/2 | 0/0 | 0/0 | 2/2 | 2/2 |
| `replSetStepDown` | 2 | 2/2 | 2/2 | 1/1 | 0/0 | 0/0 | 0/0 |
| `reshardCollection` | 7 | 7/7 | 7/7 | 0/0 | 0/0 | 0/0 | 0/0 |
| `revokePrivilegesFromRole` | 3 | 3/3 | 3/3 | 0/0 | 0/0 | 0/0 | 0/0 |
| `revokeRolesFromRole` | 3 | 3/3 | 3/3 | 0/0 | 0/0 | 1/1 | 1/1 |
| `revokeRolesFromUser` | 3 | 3/3 | 3/3 | 0/0 | 0/0 | 1/1 | 1/1 |
| `rolesInfo` | 4 | 4/4 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 |
| `rotateCertificates` | 1 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 | 0/0 |
| `setAllowMigrations` | 1 | 1/1 | 1/1 | 1/1 | 0/0 | 0/0 | 0/0 |
| `setAuditConfig` | 2 | 0/0 | 2/2 | 0/0 | 0/0 | 0/0 | 0/0 |
| `setDefaultRWConcern` | 4 | 4/4 | 4/4 | 2/2 | 0/0 | 0/0 | 0/0 |
| `setIndexCommitQuorum` | 3 | 3/3 | 3/3 | 0/0 | 0/0 | 0/0 | 0/0 |
| `setQuerySettings` | 7 | 7/7 | 7/7 | 0/0 | 0/0 | 0/0 | 0/0 |
| `setUserWriteBlockMode` | 2 | 2/2 | 2/2 | 0/0 | 0/0 | 1/1 | 1/1 |
| `shardCollection` | 8 | 8/8 | 7/7 | 0/0 | 0/0 | 0/0 | 0/0 |
| `shutdown` | 3 | 0/0 | 0/0 | 0/0 | 0/0 | 0/0 | 0/0 |
| `split` | 3 | 3/3 | 3/3 | 0/0 | 0/0 | 0/0 | 0/0 |
| `unshardCollection` | 1 | 1/1 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 |
| `update` | 16 | 16/16 | 6/6 | 15/15 | 15/15 | 2/2 | 15/15 |
| `updateRole` | 7 | 7/7 | 5/5 | 0/0 | 0/0 | 0/0 | 0/0 |
| `updateSearchIndex` | 11 | 11/11 | 11/11 | 0/0 | 0/0 | 0/0 | 0/0 |
| `updateUser` | 10 | 10/10 | 5/5 | 0/0 | 0/0 | 2/2 | 2/2 |
| `updateZoneKeyRange` | 3 | 3/3 | 3/3 | 0/0 | 0/0 | 1/1 | 1/1 |
| `usersInfo` | 6 | 6/6 | 3/3 | 0/0 | 0/0 | 0/0 | 0/0 |
| `validate` | 5 | 5/5 | 5/5 | 0/0 | 0/0 | 0/0 | 0/0 |
| `validateDBMetadata` | 3 | 3/3 | 3/3 | 0/0 | 0/0 | 0/0 | 0/0 |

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
* [`delete.deletes[].limit`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/delete.txt#L174) invalidType in `all/standalone/write_type_delete_deletes_limit` at 2. Failed positions 2.
* [`delete.deletes[].limit`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/delete.txt#L174) typePair in `all/standalone/write_type_delete_deletes_limit` at 2 with control 4. Failed positions 2, 4.
* [`fsync.fsyncLockAcquisitionTimeoutMillis`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/fsync.txt#L89) invalidType in `all/standalone/locks_type_field_int` at 2. Failed positions 2.
