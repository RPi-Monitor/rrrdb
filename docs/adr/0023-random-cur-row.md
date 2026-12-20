# Random `cur_row` at create time

`create` draws a pseudo-random initial `cur_row` per RRA, like RRDtool's `rand() % rows`, so a new file cannot be systematically distinguished from the oracle's. The draw is injectable and deterministic in tests through `create_with_cur_row`, and spec validation runs before the draw.
