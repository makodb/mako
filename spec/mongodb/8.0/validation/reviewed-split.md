# Competing predictions and rule counts

Revision `fa08d58a93` has 5,905 scheduled rules. 596 lack a pass at one or more positions.
Audit SHA-256 `c8db1616f69d91884d01cf859ce97e9bd29b6f31c66e8c0808e85625f77220f6`.

Independent predictions are explicitly linked by `publishedAgainst` to a rule on the same
MongoDB response. The other rules include server, wire, driver and private program
checks. Some private programs also test different interpretations on separate inputs.
Each rule belongs to one row. The split does not change any verdict.

| Registered rules | Every site passed | Some passed | None passed | Total |
|---|---:|---:|---:|---:|
| Other rules | 5,175 | 255 | 154 | 5,584 |
| Independent predictions | 134 | 33 | 154 | 321 |

## Evidence on the same response

For each incomplete rule, examine just the missed positions. An independent
prediction has a counterpart when the primary step passed. For a primary rule,
require a matching prediction explicitly attached to that rule. Shared obligations
on the same step get no such attribution. A different suite, history or step
cannot supply a counterpart. Private program checks have no same-response pair.

| Incomplete rules | Counterpart matched at | Some sites passed | None passed | Total |
|---|---|---:|---:|---:|
| Other rules | Every missed site | 60 | 60 | 120 |
| Other rules | At least one, fewer than all | 4 | 4 | 8 |
| Other rules | No missed site | 191 | 90 | 281 |
| Independent predictions | Every missed site | 24 | 150 | 174 |
| Independent predictions | At least one, fewer than all | 4 | 4 | 8 |
| Independent predictions | No missed site | 5 | 0 | 5 |

## Missed rule positions

A single failed step can withhold credit from several rules. These are occurrences,
so they cannot be added to the number of rules or failed operations.

| Type | Matching counterpart | No matching counterpart | Total |
|---|---:|---:|---:|
| Other rules | 900 | 6,826 | 7,726 |
| Independent predictions | 1,467 | 58 | 1,525 |

Even when a counterpart matches, the two predicates can concern different fields.
Neither a match nor the absence of a match establishes a cause. No denominator in
this report measures the entire MongoDB interface.
