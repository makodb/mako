"""Keep all ping and endSessions events, with identities related across calls."""


def summarize(observations):
    start, close = observations
    ids = start["ids"]
    pings = start["events"]
    sent = [event["command"].get("lsid") for event in pings]
    batches = [event["command"].get("endSessions", []) for event in close["events"]]
    # Compare complete documents on acquisition. Compare just the UUID across
    # batches. The contract also checks the structure of every ID document.
    held = {doc["id"] for doc in ids}
    returned = [doc.get("id") for batch in batches for doc in batch]
    start.update(events=pings[:1], otherPings=pings[1:], handleCount=len(ids),
                 pingCount=len(pings), distinctHandles=len(held), usedInOrder=sent == ids)
    close.update(batchCounts=[len(batch) for batch in batches],
                 returnedExactlyOnce=len(held) == len(returned) and held == set(returned))
