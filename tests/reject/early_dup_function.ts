// expect: ZT0001
// In an ES module a function declaration is lexical, so two of the same
// name are a SyntaxError (in CommonJS they are not:
// tests/commonjs/strict_directive.ts).
export function f(x: number): number {
  "use native"
  return x + 1
}

function g(): number { return 1 }
function g(): number { return 2 }
