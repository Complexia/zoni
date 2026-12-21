// expect: ZT0001
// `"type": "module"` in the nearest package.json makes this file an ES
// module although it has no import or export.
function f(x: number, x: number): number {
  "use native"
  return x + 1
}

globalThis.f = f
