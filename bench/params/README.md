# Helper-based JSON validator

`helpers.ts` is a strict RFC 8259 validator written the way TypeScript often is: helper functions (`skipWs`, `scanString`, `scanNumber`, `scanKey`) take a position and return the next one, and `scan(data, what)` takes a mode. It exercises interprocedural specialization of `number` parameters (journal E31): in `i = skipWs(data, i + 1)` a helper's result feeds its own argument.

`run.py` builds `helpers.ts` with each `zoni` binary it is given and times them, interleaved run by run so machine load affects each alike. Each build validates a deterministic 25,035-byte JSON text N times, alternating the full text and the text without its last byte. Every build must print N/2.

```sh
python3 bench/params/run.py BEFORE/zoni AFTER/zoni --n 10000 --runs 9
```

## Results (2026-12-21)

Intel Core i7-10750H (12 threads), Linux, Clang 22. Wall time over 9 runs at load average 5.2–5.8, with other jobs running.

| Build | min | median | max | median throughput |
| --- | --- | --- | --- | --- |
| main 65105c2 (no parameter specialized: every position is `f64`) | 2098 ms | 2139 ms | 2305 ms | 117 MB/s |
| E31 (positions are `i64`, reads proved in bounds by lowering) | 665 ms | 695 ms | 722 ms | 360 MB/s |

A second run at load average 15–18 gave medians of 3267 ms and 969 ms.

The first build's double code has its checks omitted by trap proofs. The second keeps its checks, because the callers of its helpers are not yet proved (journal E31, "Open"). One input on one machine.
