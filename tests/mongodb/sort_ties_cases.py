"""Observable tie permutations in aggregation sorts and sort-limit rewrites."""
from aggregation_replay import aggregate, capture_pipeline, compare_pipeline


def cases():
    for count in (7, 16, 17, 20, 33, 64):
        for i, key in enumerate([0, {"$mod": ["$r", 3]}, {"$floor": {"$divide": ["$r", 3]}}]):
            rows = [{"$documents": [{"r": {"$range": [0, count]}}]}, {"$unwind": "$r"}, {"$set": {"k": key}}]
            for direction in (1, -1):
                for j, end in enumerate([[], [{"$limit": 1}], [{"$limit": 3}], [{"$limit": 18}],
                                         [{"$limit": count}], [{"$skip": 3}, {"$limit": 2}]]):
                    stages = [*rows, {"$sort": {"k": direction}}, *end, {"$project": {"r": 1}}]
                    yield f"sort-{count}-{i}-{direction}-{j}", aggregate(stages, 3, 1), []


def capture(address, client):
    return capture_pipeline(address, client, "sort_ties_probe", [{"dropDatabase": 1}], cases())


def sort_ties_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
