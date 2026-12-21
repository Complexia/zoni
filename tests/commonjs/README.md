How Node loads a file decides its early errors (docs/TYPESCRIPT_SUBSET.md,
"Early errors"). Each file here is checked by `module_kinds_follow_node` in
cli/tests/conformance.rs: a file with `// run:` lines must be accepted, and
each run must print what Node prints for the same call; a file with
`// expect:` lines must be rejected with those codes (and with a message
containing each `// message:` line), and Node must refuse both to run it
(`node f.ts`) and to import it (as the runner does), with an error
containing each `// node:` line. The package directories test the nearest
`package.json`'s `"type"`.

Most files cover one early error or type-stripping rule: the strict mode
directive as type stripping and V8 each see it (`strict_*`, `swc_*`),
reserved names in declarations type stripping keeps or erases
(`reserved_*`, `type_only_names.ts`), the TypeScript Node's type stripping
refuses or erases (`strip_*`, `module_keyword*`, `abstract_*`), where swc
reserves `await` (`await_*`, `strict_before_import.ts`), the export checks
of an ES module (`export_*`), and the other early errors (`legacy_octal.ts`,
`strict_delete.ts`, `import_type_html_comment.ts`, `with_statement.ts`,
...).

The test runs a copy of this directory in a fresh temporary directory, with a
`package.json` without `"type"` at its root, so no `package.json` above the
checkout changes how these files load. The copy also gets the cases that are
better not committed: package configs that Node reads in its own way or
refuses (`package-configs/`: escaped keys and values, duplicates, skipped
values, trailing text, `"exports"` that is not JSON, invalid files),
symbolic links (Node decides kind and extension by the real path) and a
byte order mark before
a hashbang (`bom_hashbang*.ts`).
