// expect: ZT0001
// message: legacy octal escape
// node: Legacy octal escape is not permitted in strict mode
// With an `import type`, the parser reads the file as a module, where a
// legacy octal escape is an error, though the file then runs as CommonJS.
import type { Missing } from "./does-not-exist.js"
var s = "\1"
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f }
