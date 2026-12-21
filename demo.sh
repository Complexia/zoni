#!/usr/bin/env bash
# The Zoni demo: every headline claim, checked. Each step prints PASS or FAIL
# and the script exits non-zero if any step fails.
#
# Needs: cargo, z3 (on PATH or ZONI_Z3=/path/to/z3), clang. Optional: node,
# rustc, and a bootstrapped Rattle checkout (ZONI_RATTLE) with Bazel
# (ZONI_BAZEL). Steps that need them are skipped without them.
#
#   ./demo.sh            # everything except the benchmark
#   ./demo.sh --bench    # also the HTTP benchmark (about a minute)

set -u
cd "$(dirname "$0")"
failures=0
zoni=target/release/zoni

step() { printf '\n\033[1m== %s\033[0m\n' "$1"; }
pass() { printf '\033[32mPASS\033[0m %s\n' "$1"; }
fail() { printf '\033[31mFAIL\033[0m %s\n' "$1"; failures=$((failures + 1)); }
have() { command -v "$1" >/dev/null 2>&1; }
# expect DESCRIPTION PATTERN COMMAND...: the output must contain PATTERN.
expect() {
  local what=$1 pattern=$2
  shift 2
  local out
  out=$("$@" 2>&1)
  if grep -qE -- "$pattern" <<<"$out"; then pass "$what"; else fail "$what"; echo "$out" | tail -20; fi
}

if [ -z "${ZONI_Z3:-}" ] && ! have z3; then
  echo "error: z3 not found; install it or set ZONI_Z3" >&2
  exit 2
fi

step "Build"
cargo build --release -q && pass "cargo build --release" || { fail "cargo build"; exit 1; }
mkdir -p out

step "1. A TypeScript function becomes a native executable"
expect "readLength is eligible for native compilation" "native +readLength" $zoni check examples/packet/packet.ts
$zoni build examples/packet/packet.ts -o out/demo-packet 2>/dev/null
expect "ff ff ff ff reads as 4294967295 natively" "^4294967295$" out/demo-packet readLength hex:ffffffff
expect "the signed variant reads -1" "^-1$" out/demo-packet readLengthSigned hex:ffffffff

step "2. Z3 proves the TypeScript contract, and refutes the signed mistake"
out=$($zoni prove examples/packet/packet.ts 2>&1)
if grep -A20 '^readLength$' <<<"$out" | grep -q "8/8 obligations proved"; then pass "readLength: all obligations proved"; else fail "readLength proof"; echo "$out"; fi
if grep -A8 '^readLengthSigned$' <<<"$out" | grep -q "REFUTED"; then pass "readLengthSigned: refuted with a replayed counterexample"; else fail "readLengthSigned refutation"; echo "$out"; fi
expect "IEEE edges: NaN passes a clamp's guards" "x = NaN" $zoni prove tests/soundness/ts_numbers.ts --function clampByte
expect "a TypeScript loop with invariants is proved" "9/9 obligations proved" $zoni prove tests/soundness/ts_loops.ts --function sumTo

step "3. The credit transfer (.zn) is proved; each planted mistake is caught"
expect "transfer.zn: every claim proved" "contract .* proved" $zoni verify examples/ledger/transfer.zn
expect "allocating helper: hidden allocation (ZV0102)" "ZV0102" $zoni verify examples/ledger/mistakes/allocating-helper.zn
expect "omitted credit: conservation refuted (ZP0001)" "ZP0001.*ensures clause 2" $zoni verify examples/ledger/mistakes/omitted-credit.zn
expect "rejects every transfer: false success refuted (ZP0001)" "ZP0001.*ensures clause 1" $zoni verify examples/ledger/mistakes/rejects-all.zn
expect "use after move is rejected (ZN0202)" "ZN0202" $zoni check tests/reject/zn_use_after_move.zn
expect "a double mutable borrow is rejected (ZN0205)" "ZN0205" $zoni check tests/reject/zn_double_borrow.zn

step "4. Hidden allocation in TypeScript is caught, and the repair verifies"
expect "buf.slice in a helper: ZV0102 with the call path" "ZV0102" $zoni verify examples/http/tasks/case-insensitive-attempt.ts
expect "the in-place version verifies" "heap allocations per call +0 +proved" $zoni verify examples/http/headers.ts

step "5. Every engine agrees"
flags=()
have clang && flags+=(--native)
have rustc && flags+=(--rust)
have node || flags+=(--no-node)
for f in examples/packet/packet.ts examples/http/headers.ts examples/ledger/transfer.zn bench/http/headers.zn; do
  expect "$f: 0 mismatches (${flags[*]})" " 0 mismatches" $zoni diff "$f" "${flags[@]}"
done

step "6. Evidence goes stale when code changes"
tmp=$(mktemp -d)
cp examples/ledger/transfer.zn "$tmp/t.zn"
$zoni verify "$tmp/t.zn" --save "$tmp/e.json" >/dev/null 2>&1
expect "fresh evidence is current" "current" $zoni evidence "$tmp/e.json"
# Only the helper's body: the contracts mention the same bound.
sed -i 's/^    memo.len() <= MAX_MEMO$/    memo.len() < MAX_MEMO/' "$tmp/t.zn"
expect "editing a helper makes its callers stale" "outcome .*STALE.*callee .memo_ok." $zoni evidence "$tmp/e.json"
rm -rf "$tmp"

if [ -n "${ZONI_RATTLE:-}" ] && [ -n "${ZONI_BAZEL:-}" ]; then
  step "7. Rattle proves the native executable"
  expect "packet.ts builds proved (no undefined behavior, never panics)" "built out/demo-proved" \
    $zoni build --backend rattle --proved examples/packet/packet.ts -o out/demo-proved
  # The value clause (bytes[0] * 16777216 + ...) reads the slice's contents,
  # which have no Rattle translation; Z3 proves it on Core (step 2).
  expect "Rattle proves readLength's range clauses about the machine code" "readLength.: Rattle proved 2 ensures clause.s. about the compiled code, for every call that returns; 1 clause.s. have no exact integer restatement" \
    $zoni build --backend rattle --proved examples/packet/packet.ts -o out/demo-proved
  expect "the signed variant's false contract is not proved" "readLengthSigned.: 1 ensures clause.s. left out" \
    $zoni build --backend rattle --proved examples/packet/packet.ts -o out/demo-proved
  expect "Rattle proves the ledger transfer's nine clauses" "transfer.: Rattle proved 9 ensures clause" \
    $zoni build --backend rattle --proved examples/ledger/transfer.zn -o out/demo-ledger
  expect "the HTTP parser's loop contracts are proved" "parse_uint.: Rattle proved 2 ensures clause" \
    $zoni build --backend rattle --proved bench/http/headers.zn -o out/demo-headers
  expect "the proved executable reads 4294967295" "^4294967295$" out/demo-proved readLength hex:ffffffff
  expect "the proved executable agrees with Node and the interpreter" " 0 mismatches" $zoni diff examples/packet/packet.ts --rattle-proved
else
  step "7. Rattle (skipped: set ZONI_RATTLE to a bootstrapped Rattle checkout and ZONI_BAZEL to bazel)"
fi

if [ "${1:-}" = "--bench" ]; then
  step "8. HTTP header benchmark"
  python3 bench/http/run.py 2000000 3 && pass "checksums agree" || fail "benchmark"
fi

echo
if [ $failures = 0 ]; then printf '\033[32mAll steps passed.\033[0m\n'; else printf '\033[31m%d step(s) failed.\033[0m\n' $failures; fi
exit $((failures > 0))
