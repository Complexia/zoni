// Type stripping erases abstract members whole, with their decorators,
// modifiers and `accessor`, and erases overloads with their decorators,
// also where oxc's parser reports a TypeScript grammar error that swc does
// not (`static abstract`, `private abstract`, `abstract async`, an
// abstract method with a private name, a decorator on an overload, a
// generator overload).
// run: f 2
function dec(..._: any[]): any {}
abstract class A {
  abstract accessor x: number
  protected abstract accessor z: number
  @dec abstract y: number
  @dec abstract accessor w: string
  @dec abstract m(): void
  static abstract s: number
  private abstract p(): void
  abstract async q(): Promise<void>
  abstract *r(): Iterator<number>
  static abstract #t(): void
  abstract get #u(): number
  static abstract ["constructor"](): void
}
class B {
  @dec m(): void
  m() {}
  @dec constructor()
  constructor() {}
}
function* g(): Iterator<number>
function* g() { yield 1 }
declare function* h(): Iterator<number>
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f, A, B, g }
