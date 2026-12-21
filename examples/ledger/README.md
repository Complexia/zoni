# Credit transfer

The second task of the first experiment. `transfer.zn` moves credits between two accounts. Its contract is the specification:

- the transfer succeeds exactly when the sender has the funds, the recipient cannot overflow and the memo fits;
- on success the total is conserved and the sender loses exactly `amount`;
- on failure both accounts are unchanged, and the error says why: `MemoTooLong` first, then `InsufficientFunds`, then `RecipientOverflow`;
- it mutates only `from` and `to`, never allocates and never traps.

```sh
zoni prove  examples/ledger/transfer.zn      # every obligation proved
zoni verify examples/ledger/transfer.zn      # evidence report
zoni diff   examples/ledger/transfer.zn --native
```

`mistakes/` holds three plausible edits that are wrong:

| File | Mistake | Caught by |
| --- | --- | --- |
| `allocating-helper.zn` | The memo check copies the memo to the heap | `ZV0102` with the call path `transfer → memo_ok → to_vec` |
| `omitted-credit.zn` | The recipient is never credited | `ZP0001` on the conservation clause, with a replayed counterexample |
| `rejects-all.zn` | A disabled feature flag rejects every transfer | `ZP0001` on `success iff ...`, with the `return` that ran |

All three pass `zoni check`, never trap, and allocate nothing beyond the first. Tests that only check for crashes would pass all three. See `docs/JOURNAL.md` (E5, E6) for the runs, including fresh agents repairing each one from the diagnostics alone.
