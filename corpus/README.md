# The compatibility corpus

These are open-source TypeScript projects, pinned to exact commits, for `zoni analyze` (the compatibility scoreboard). The results are in [docs/COMPATIBILITY.md](../docs/COMPATIBILITY.md).

| File | Contents |
| --- | --- |
| `corpus.toml` | Each project's repository, tag, commit, license, license file and analyzed path |
| `fetch.sh` | Shallow-clones each project at its tag into `src/<name>` and checks that HEAD is the pinned commit. If the tag has moved, it fetches the commit itself. Projects already at their commit are left alone |
| `analyze.sh` | Runs `zoni analyze` from `src/`, with one root per project. Extra arguments are passed through |
| `tables.py` | Rewrites the measured tables of docs/COMPATIBILITY.md from `analyze.sh --build --prove --json` output |
| `projects.awk` | Reads `corpus.toml` for the two scripts |

`src/` is ignored by git. Third-party source is never committed.

## Reproduce

```sh
cargo build --release
corpus/fetch.sh                  # needs git and network access
corpus/analyze.sh                # the text report
corpus/analyze.sh --json > /tmp/scoreboard.json
ZONI_Z3=/path/to/z3 corpus/analyze.sh --build --prove   # every stage (clang and Z3)
```

`ZONI=/path/to/zoni` selects another binary. The output is deterministic: the same Zoni commit and corpus pins give byte-identical JSON.

## Adding a project

1. Pick a release tag.
2. Clone it and record `git rev-parse HEAD` as `commit`.
3. Read the license in the clone and record it with its `license_file`. Use permissive licenses only (MIT, ISC, Apache-2.0, BSD).
4. Set `analyze` to the source directory. Libraries usually keep source in `src`. For a monorepo, use the package's `src`.
5. Run `fetch.sh`, then `analyze.sh`. Update docs/COMPATIBILITY.md with the new numbers and the Zoni commit that produced them.
