How Node loads a file decides its early errors (docs/TYPESCRIPT_SUBSET.md,
"Early errors"). Each file here is checked by `module_kinds_follow_node` in
cli/tests/conformance.rs: a file with `// run:` lines must be accepted, and
each run must print what Node prints for the same call; a file with
`// expect:` lines must be rejected with those codes (and with a message
containing each `// message:` line), and Node must refuse to load it with an
error containing each `// node:` line. The package directories test the
nearest `package.json`'s `"type"`.

The test runs a copy of this directory in a fresh temporary directory, with a
`package.json` without `"type"` at its root, so no `package.json` above the
checkout changes how these files load. The copy also gets the cases that are
better not committed: invalid package configs (`package-configs/`) and
symbolic links (Node decides by the real path).
