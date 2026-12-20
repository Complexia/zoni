// A `break` in a do-while's condition step must leave that loop, not the
// loop around it (the Rust and Rattle backends left the outer loop).
export function nestedDoWhile(n: number): number {
  "use native"
  let s = 0
  for (let k = 0; k < 3; k++) {
    let g = 0
    do {
      g++
      s += k
    } while (g < n)
    s += 100
  }
  return s
}
// @numbers nestedDoWhile 0 1 2 5
