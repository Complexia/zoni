// expect: ZT0001
// message: `eval` cannot be declared in a file with an `import` or `export` statement
// node: 'eval' and 'arguments' cannot be used as a binding identifier in strict mode
// Nor a type-only import specifier renamed with `as` (one without `as` is
// not checked: type_only_names.ts).
import { type Missing as eval } from "./does-not-exist.js"
function f(x: number): number {
  "use native"
  return x + 1
}

globalThis.f = f
