How Node loads a file decides its early errors (docs/TYPESCRIPT_SUBSET.md,
"Early errors"). Each file here is checked by `module_kinds_follow_node` in
cli/tests/conformance.rs: a file with `// run:` lines must be accepted, and
each run must print what Node prints for the same call; a file with
`// expect:` lines must be rejected with those codes, and Node must refuse to
load it too. The package directories test the nearest `package.json`'s
`"type"`.
