# `zoni.toml`

A project file lists what `zoni build` builds, so a project does not need a script of command lines. `zoni build` with no FILE reads the nearest `zoni.toml`, in the current directory or a parent, prints which one (`using ../zoni.toml`), and builds every output it lists, in order, stopping at the first failure. `zoni build --name NAME` builds one.

The search stops after the first directory that holds `.git` (the repository's root) or is `$HOME`, so a `zoni.toml` in a shared parent directory is never picked up: its `cc` is a command that zoni runs. A `zoni.toml` that the current user does not own, or a symlink to one, is an error rather than a project.

`zoni build FILE` does not read `zoni.toml`. If the nearest one builds FILE with `strict = true` or `proved = true` and the command line does not ask for the same, zoni prints a warning that the project file is ignored.

```toml
# One [[build]] table per output.
[[build]]
name = "addon"                          # optional; default: the output's file name
source = "../json/json.ts"              # required: the .ts or .zn file
output = "build/json.node"              # required: the executable or addon
target = "node"                         # "exe" (default) or "node"
backend = "c"                           # "c" (default), "rust" or "rattle"
strict = true                           # --strict (default false)
evidence = "build/json.evidence.json"   # --evidence (default: none)

[[build]]
source = "../json/json.ts"
output = "build/json"                   # an executable, named `json`
strict = true
```

## Keys

Every `[[build]]` table takes these keys and no others:

| Key | Type | Default | Command-line equivalent |
| --- | --- | --- | --- |
| `source` | path | required | FILE |
| `output` | path | required | `-o` |
| `name` | string | the output's file name | selected with `--name` |
| `target` | `"exe"` or `"node"` | `"exe"` | `--target` |
| `backend` | `"c"`, `"rust"` or `"rattle"` | `"c"` | `--backend` |
| `strict` | boolean | `false` | `--strict` |
| `proved` | boolean (needs `backend = "rattle"`) | `false` | `--proved` |
| `evidence` | path | none | `--evidence` |
| `trap_proofs` | boolean | `true` | `false` is `--no-trap-proofs` |
| `cc` | string | `"clang"` | `--cc` |
| `opt` | `"-O0"`, `"-O1"`, `"-O2"`, `"-O3"`, `"-Os"`, `"-Oz"` or `"-Og"` | `"-O2"` | `--opt` |

- Paths are relative to the directory that holds `zoni.toml`, wherever `zoni build` runs. Missing parent directories of `output` and `evidence` are created.
- With `target = "node"`, the TypeScript declarations go next to the output with the extension `.d.ts`, as on the command line, and never replace a `.d.ts` that zoni did not write.
- `cc` is trusted: it is run as given, and the build's evidence records it and `opt`. `opt` takes only an optimization level, on the command line too: `-Ofast` would enable fast-math, which breaks JavaScript number semantics, and a `-D` or `-U` could redefine the runtime's guards (such as `ZN_MAX_DEPTH`).
- There is no `verified` key. The settings that request a guarantee are `strict` (every guarantee the source states must be established, or the build fails and leaves nothing) and `proved` (Rattle proves the executable free of undefined behavior; see docs/TRUST.md).

## Errors

The file is checked before anything is built. Each of these is an error, with the file, line and column where the TOML parser gives them:

- an unknown key, in a `[[build]]` table or at the top level (a misspelled `stirct = true` must not build without the strict check);
- a value of the wrong type (`strict = "yes"`), an unknown `target` or `backend`, an empty string for a path, `cc` or `opt`;
- no `[[build]]` table, a missing `source` or `output`;
- two builds with the same name;
- two files written by the builds (outputs, evidence, `.d.ts` files, and with `--emit-c` the emitted sources) that are the same file, however spelled (`b/p` and `./b/p`), or through a hard link or a symlink; or a written file that is any build's source;
- `target = "node"` with a backend other than `c`, or `proved = true` with a backend other than `rattle`.

## Command-line flags

Flags given with `zoni build` (no FILE) apply to every selected build and override its settings: `-o`, `--target`, `--backend`, `--cc`, `--opt`, `--evidence`, `--no-trap-proofs`, `--no-lower`, `--emit-c`. `-o` and `--evidence` name one file, so they need a single selected build (`--name`). Flags that add a guarantee (`--strict`, `--proved`) or keep more checks (`--no-trap-proofs`) are always accepted.

A flag never silently weakens what the file asks for. If one would drop a requested guarantee, the build fails before anything is built:

| File | Flag | Effect |
| --- | --- | --- |
| `strict = true` | `--no-strict` | error, unless `--allow-weaker` |
| `proved = true` | `--backend c` or `--backend rust` | error, unless `--allow-weaker` |

`--proved` without `--backend rattle` (in the file or on the command line) is an error in both modes, not a silent C build.

With `--allow-weaker`, each dropped guarantee is printed as a warning, and the build's evidence (if any) records what was actually checked. `trap_proofs = false` in the file has no command-line counterpart that turns proofs back on.

## Intermediate files

No build writes its intermediates next to the output. The generated C, Rust or Rattle source, objects and link outputs go to a fresh private directory under the system's temporary directory (`TMPDIR`), mode 0700, which is removed when the build ends: when it succeeds or fails, and when SIGINT, SIGTERM or SIGHUP interrupts it (a handler removes the directory and re-raises the signal). SIGKILL leaves it behind.

For every build, the source, the output, the evidence, the `.d.ts` (addons) and the emitted source (`--emit-c`) must be different files. They are compared as normalized absolute paths (the existing parent directory canonicalized) and, once they exist, by device and inode, so neither another spelling nor a hard link nor a symlink gets past the check. The evidence is written to a new file in the same directory and renamed into place, which replaces a link there rather than writing through it.

`--emit-c` also writes the generated source next to the output (`.c`, `.rs` or `.rt`), but replaces an existing file only if it is not a symbolic link and starts with zoni's `Generated by zoni from` line; otherwise the build fails before writing anything. The same rule protects the addon's `.d.ts`. `--emit-c` is refused with `--backend rattle --proved`. A failed strict build removes the output and the generated files it wrote, and nothing else.

## Reproducible outputs

Building the same source with the same flags and toolchain gives a byte-identical executable or addon, whatever the output is called, where it goes and where zoni runs (`builds_are_deterministic` in `cli/tests/conformance.rs` checks the C executable, the addon and the `rust` backend). The intermediate source always has the same name, because the C compiler records it in the symbol table and rustc in panic locations. Trap proofs, which decide which checks the C omits, run under a fixed Z3 resource budget (10M per query) rather than a timeout, so a loaded machine decides as an idle one does, as long as no query reaches the 30 s wall-clock backstop first. Under heavy load a query can, and then that function keeps its checks, so the bytes differ from an unloaded build. The build prints which functions had their checks omitted, which tells the two apart. The addon's `.d.ts` names the source path as given on the command line or in `zoni.toml`, so it differs between spellings of that path in its first line only. A different Clang, rustc, Z3 or zoni version may produce different bytes.

An example project is [examples/addon-app](../examples/addon-app/README.md).
