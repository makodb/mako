"""Commands absent from MongoDB 8.0 Community standalone command discovery.

These cases cover dispatch on a standalone endpoint only. Router execution and
commands restricted to another edition still have separate inventory entries.
"""
from aggregation_replay import capture_commands, compare_pipeline
from replica_commands_cases import envelopes, standalone

ABSENT = [
    "abortMoveCollection", "abortReshardCollection", "abortUnshardCollection", "addShard",
    "addShardToZone", "balancerCollectionStatus", "balancerStart", "balancerStatus",
    "balancerStop", "checkMetadataConsistency", "cleanupReshardCollection", "clearJumboFlag",
    "commitReshardCollection", "configureCollectionBalancing", "enableSharding", "getAuditConfig",
    "isdbgrid", "listShards", "logApplicationMessage", "mergeAllChunksOnShard",
    "moveChunk", "moveCollection", "movePrimary", "moveRange",
    "recreateRangeDeletionTasks", "refineCollectionShardKey", "removeShard", "removeShardFromZone",
    "repairShardedCollectionChunksHistory", "resetPlacementHistory", "reshardCollection",
    "setAllowMigrations", "setAuditConfig", "shardCollection", "shardConnPoolStats",
    "split", "transitionFromDedicatedConfigServer", "transitionToDedicatedConfigServer", "unsetSharding",
    "unshardCollection", "untrackUnshardedCollection", "updateZoneKeyRange",
]


def capture(address, client):
    standalone(address, client)
    with client(address) as conn:
        known = conn.admin.command("listCommands")["commands"]
        assert not set(known).intersection(ABSENT)
    records = capture_commands(address, client, "admin", envelopes(ABSENT))
    assert all(r["expected"].get("code") == 59 for r in records)
    return records


def router_commands_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
