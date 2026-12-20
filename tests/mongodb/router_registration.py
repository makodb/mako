"""Check real seed-list registration and the scope of the Community server."""
from retry_writes import send


def member(direct):
    hello = direct.admin.command("hello")
    return hello["setName"], hello["me"]


def check(address, config, q, db="admin"):
    reply = send(address, {**q, "$db": db})
    fields = [(key, value) for key, value in reply.items()
              if key not in {"$clusterTime", "operationTime", "topologyVersion"}]
    return [(key, value.replace(config, "<member>") if isinstance(value, str) else value)
            for key, value in fields]


def dedicated(conn, direct, address):
    cfg, host = member(direct)
    uri = f"{cfg}/{host}"
    checks = []
    for q in ({"netstat": 1}, {"addShard": uri}, {"addShard": host}, {"addshard": uri, "name": "config"},
              {"addShard": uri, "name": "other"}, {"addShard": uri, "name": None}):
        checks.append(check(address, host, q))
    assert not conn.admin.command("listShards")["shards"]
    return checks


def retry(conn, direct, address):
    cfg, host = member(direct)
    before, = conn.admin.command("listShards")["shards"]
    uri = f"{cfg}/{host}"
    assert uri == before["host"]
    checks = []
    for q in ({"addShard": uri}, {"addshard": uri, "name": "config"}, {"addShard": f"{uri},{host}"}):
        result = check(address, host, q)
        assert result == [("shardAdded", "config"), ("ok", 1.0)], result
        checks.append(result)
    for q in ({"addShard": uri, "name": "other"}, {"addShard": host}, {"addShard": f"other/{host}"},
              {"addShard": f"{cfg}/localhost:{host.split(':')[1]}"}, {"addShard": f"{uri},other"},
              {"addShard": f"{uri},"}, {"addShard": uri, "maxSize": 0}):
        result = check(address, host, q)
        assert dict(result)["ok"] == 0, (q, result)
        checks.append(result)
    after, = conn.admin.command("listShards")["shards"]
    assert after == {**before, "replSetConfigVersion": after["replSetConfigVersion"]}
    return checks


def run(conn, direct, address):
    cfg, host = member(direct)
    uri = f"{cfg}/{host}"
    checks = retry(conn, direct, address)
    assert conn.admin.command("netstat")["configserver"] == uri
    for key, value in [("addShard", uri), ("addshard", uri), ("netstat", 1)]:
        for db in ("admin", "shop", "local"):
            for options in ({}, {"help": True}, {"unknown": True}, {"apiVersion": "1", "apiStrict": True},
                            {"readConcern": {"level": "majority"}}, {"writeConcern": {"w": 1}}):
                checks.append(check(address, host, {key: value, **options}, db))
    for target in [1, True, {}, None, [], "", "set/", "a:b:c", "a:", "[xyz", "a:0", "a:65536", "a:-1",
                   "a:10000000000", "a:bad", "[::1]:0", "a,b", "a,b,c", "mongodb://" + host,
                   "set/example.invalid:1234", f"{cfg}/[::1]", f"{host},{host}"]:
        checks.append(check(address, host, {"addShard": target}))
    for options in ({"name": ""}, {"name": True}, {"name": {}}, {"name": 1, "maxSize": None},
                    {"name": "", "maxSize": 42}, {"maxSize": None}, {"allowLocalhost": False}):
        checks.append(check(address, host, {"addShard": uri, **options}))
    for name in ("getAuditConfig", "setAuditConfig", "logApplicationMessage", "shardConnPoolStats", "unsetSharding"):
        for endpoint in [address, host]:
            for options in ({}, {"help": True}):
                result = check(endpoint, host, {name: 1, **options})
                assert dict(result)["code"] == 59
                checks.append(result)
    return checks
