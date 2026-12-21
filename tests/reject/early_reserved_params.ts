// expect: ZT0001
// Words reserved in strict mode cannot name parameters. Each function is
// rejected (cli/tests/conformance.rs counts them).
export function a(yield: number): number {
  "use native"
  return yield + 1
}

export function b(static: number): number {
  "use native"
  return static + 1
}

export function c(implements: number): number {
  "use native"
  return implements + 1
}

export function d(let: number): number {
  "use native"
  return let + 1
}

export function e(package: number): number {
  "use native"
  return package + 1
}
