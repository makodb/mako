"""Monitor a URI-configured client on isolated deployments."""

import time

from mongo80 import lag_prose
from mongo80.terms import Violation, check


def observe(ports, step):
    from pymongo import MongoClient
    from helper_target import observer
    from heartbeat_target import Samples

    req = step.request
    host = "localhost" if step.command == "insert" else "127.0.0.1"
    server = (host, ports[0])
    uri = f"mongodb://{host}:{ports[0]}/?{req['query']}"
    if step.command == "ping":
        samples = Samples((server,))
        with MongoClient(uri, event_listeners=samples.listeners(), **req["options"]) as client:
            ok = client.admin.command("ping")["ok"] == 1
            with samples.changed:
                samples.changed.wait_for(lambda: len(samples.arrivals[server]) >= 3, req["waitMS"] / 1000)
                seen = samples.arrivals[server][:3]
            return {"ok": ok, "intervalsUS": [(b - a) // 1000 for a, b in zip(seen, seen[1:])]}
    if step.command == "insert":
        dates, inserted = [], []
        with MongoClient(uri, **req["options"]) as client:
            collection = client[req["database"]][req["collection"]]
            for i, doc in enumerate(req["writes"]):
                if i:
                    time.sleep(req["waitMS"] / 1000)
                inserted.append(collection.insert_one(dict(doc)).inserted_id)
                time.sleep(req["waitMS"] / 1000)
                description = client.topology_description.server_descriptions().get(server)
                last = description.last_write_date if description else None
                dates.append(round(last * 1000) if last is not None else 0)
        return {"inserted": inserted, "datesMS": dates, "advanceMS": dates[1] - dates[0]}
    if step.command != "find" or len(ports) != 2:
        raise ValueError("unregistered staleness probe")
    listener = observer((server,))
    with MongoClient(uri, event_listeners=[listener], **req["options"]) as client:
        listener.active = True
        row = client[req["database"]][req["collection"]].find_one({})
        listener.active = False
    return {"row": row, "starts": [e for e in listener.events if "find" in e["command"]]}


def summarize(records, observed):
    planned = [(name, step) for name, _, step in observed if name.startswith(lag_prose.PREFIX)
               and step.command in ("ping", "insert")]
    if type(records) is not list or len(records) != len(planned):
        raise ValueError("missing or extra staleness timings")
    index = dict(planned)
    for record in records:
        if (type(record) is not dict or set(record) != {"history", "sample"}
                or type(record["history"]) is not str or record["history"] not in index):
            raise ValueError("invalid staleness location")
        step = index.pop(record["history"])
        sample = record["sample"]
        try:
            check(step.expect, sample, {})
        except Violation as error:
            raise ValueError("unverified staleness timing") from error
        if step.command == "insert":
            first, second = sample["datesMS"]
            if type(sample["advanceMS"]) is not int or second - first != sample["advanceMS"]:
                raise ValueError("inconsistent lastWriteDate change")
        elif any(type(n) is not int for n in sample["intervalsUS"]):
            raise ValueError("invalid heartbeat units")
    return records
