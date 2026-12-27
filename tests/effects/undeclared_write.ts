// `effects { }` says the function changes nothing. It writes in a callee,
// through a view (cli/tests/conformance.rs, `undeclared_writes_are_caught`).
function put(a: Uint8Array): void {
  "use native"
  a.subarray(1)[0] = 1
}
export function f(out: Uint8Array): void {
  "use native"
  "effects { }"
  put(out)
}
