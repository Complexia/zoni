# The `.zn` language (v0)

`.zn` is a small systems language for code that agents maintain. It has Rust-like syntax, checked integer arithmetic, structs, C-like enums, read-only slices, exclusive `&mut` borrows and contracts written next to the signature. It lowers to the same Core as Zoni TypeScript. The interpreter, the C backend, `zoni verify` and `zoni prove` all work on it unchanged.

```zn
type Credits = u64

struct Account {
    id: u64,
    balance: Credits,
}

enum TransferError {
    InsufficientFunds,
    RecipientOverflow,
}

pub fn transfer(from: &mut Account, to: &mut Account, amount: Credits) -> Result<(), TransferError>
    requires from.id != to.id
    requires amount > 0
    ensures success iff old(from.balance) >= amount and old(to.balance) + amount <= Credits.max
    ensures success implies from.balance + to.balance == old(from.balance) + old(to.balance)
    ensures failure implies unchanged(from, to)
    effects { mutate(from), mutate(to) }
    allocations 0
    panics never
{
    if from.balance < amount {
        return Err(TransferError.InsufficientFunds)
    }
    if to.balance > Credits.max - amount {
        return Err(TransferError.RecipientOverflow)
    }
    from.balance -= amount
    to.balance += amount
    Ok(())
}
```

See `examples/ledger/` for the full program and three planted mistakes.

## Items

| Item | Meaning |
| --- | --- |
| `struct S { f: T, ... }` | A record. `@copy struct S` makes it copyable. Otherwise passing or assigning it whole moves it |
| `enum E { A, B }` | A C-like enum. Values are written `E.A` |
| `type N = T` | An alias |
| `const C: T = e` | A constant, inlined at each use |
| `fn f(...) -> T clauses { body }` | A function. `pub fn` is exported (callable from the native executable and from `zoni diff`) |

## Types

`u8`, `u16`, `u32`, `u64`, `usize`, `i8`, `i16`, `i32`, `i64`, `bool`, `f64`, `&[T]` (read-only slice), `Option<T>`, `Vec<T>` (owned buffer: creating one allocates), structs, enums and aliases. `Result<(), E>` is allowed as a return type, for an enum `E`.

Parameters are passed by value (`x: T`), as a shared borrow (`x: &T`, read-only) or as an exclusive borrow (`x: &mut T`). Call sites write the borrow explicitly: `f(&a)`, `g(&mut a)`.

## Statements and expressions

`let x = e`, `let mut x: T = e`, assignment and compound assignment (`+=`, `-=`, `*=`, `/=`, `%=`, `&=`, `|=`, `^=`, `<<=`, `>>=`) to locals and fields, `if`/`else`, `while c invariant I { ... }`, `for i in a..b invariant I { ... }`, `return`, `break`, `continue`. A final expression in a function body is its result. Semicolons are optional.

Operators, from loosest to tightest: `implies`/`iff` (contracts only), `or`/`||`, `and`/`&&`, comparisons, `|`, `^`, `&`, shifts, `+`/`-`, `*`/`/`/`%`, unary `-`/`not`/`!`/`~`, `as`, then postfix (calls, `.field`, `.method()`, `[i]`, `[a..b]`).

Integer literals take their type from context: the other operand, the annotation, the parameter, the field or the return type. An unannotated `let n = 0` takes the type of its first use. There are no implicit conversions. `e as T` is a *checked* conversion: it traps when the value does not fit.

Methods: on slices `len`, `get`, `to_vec` (allocates) and `[a..b]` (a sub-view, no copy). On `Option` `is_some`, `is_none`, `unwrap` and `unwrap_or`. On a `Result` `is_ok`, `is_err` and `unwrap_err`. On integers `wrapping_add/sub/mul/shl/shr` and `saturating_add/sub`, plus `to_ascii_lowercase` on `u8`. `T.max`, `T.min` and `T.bits` give integer type constants.

## Arithmetic

Integer `+ - * / % << >>` and negation are checked. They trap on overflow, on division by zero, and on a shift amount at or above the bit width. Bitwise `& | ^ ~` never trap. Slice indexing traps when out of bounds. Use the `wrapping_*` and `saturating_*` methods for modular or clamped arithmetic.

## Ownership

- Values of a non-`@copy` struct move when passed by value, assigned whole, returned or put in a struct literal. Using one after a move is `ZN0202`. Moving one inside a loop that declared it outside is `ZN0203`. Moving out of a field or out of a borrow is `ZN0204`.
- At a call, a place borrowed `&mut` may not be borrowed again, mutably or not, in the same call (`ZN0205`). Two `&mut` arguments therefore never alias. Core relies on that to model `&mut` as copy-in, copy-out.
- Assignment needs `let mut` or a `&mut` parameter (`ZN0201`). Shared borrows are read-only, and so are slices.

## Contracts

Clauses follow the signature:

| Clause | Meaning |
| --- | --- |
| `requires P` | The caller must establish `P` |
| `ensures Q` | `Q` holds when the function returns. `old(e)` is `e` on entry. `result` is the return value. `success` and `failure` are `result.is_ok()` and `result.is_err()`, and `result.unwrap_err()` is the error of a failure (`failure implies result.unwrap_err() == E.Variant`). `unchanged(a, b)` says every field of `a` and `b` equals its entry value |
| `invariant I` (on loops) | `I` holds each time the condition is about to be evaluated |
| `decreases e1, e2` (on `while` loops) | Termination: an integer measure, compared lexicographically, that is never negative when the body runs and is smaller after every iteration |
| `decreases e1, e2` (on functions) | Termination of recursion: every call within a recursive cycle makes the callee's measure, on its arguments, smaller than the caller's on entry, which is never negative. Every function in the cycle needs one, of the same length |
| `effects { alloc, panic, mutate(p) }` | The complete set of effects. Writing to a `&mut` parameter that is not listed is `ZN0302`. Traps are governed by `panics never` |
| `allocations N` | At most `N` heap allocations per call |
| `panics never` | No trap is reachable when `requires` holds |

Arithmetic inside contracts is mathematical: `old(to.balance) + amount <= Credits.max` means what it says and cannot overflow. A `for` loop gets an implicit invariant `start <= i and (i <= end or i == start)` and the implicit measure `end - i`, so it needs no `decreases`. A function returning `Result<(), E>` gets the implied postcondition that an error value is a variant of `E`.

## Checking

```sh
zoni check  file.zn        # parse, type and ownership check
zoni run    file.zn f 1 2  # interpreter (--contracts checks clauses at run time)
zoni prove  file.zn        # Z3: every trap site, callee precondition, invariant and postcondition
zoni verify file.zn        # effects, allocation bounds, proofs, and the evidence report
zoni verify file.zn --save evidence.json && zoni evidence evidence.json
zoni build  file.zn        # native executable through the C backend
zoni diff   file.zn --native   # interpreter vs native on generated cases
```

## Not yet

Generic functions, traits, `match`, data-carrying enums, `Result` with a payload, mutable slices, heap containers beyond `Vec` from `to_vec`, modules and imports, closures, strings, recursion in proofs (recursive calls are treated as unknown), and quantifiers in contracts.
