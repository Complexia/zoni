// expect: ZT0001
// node: 'static' modifier cannot appear on a constructor declaration
// message: 'static' modifier cannot be used with 'abstract' modifier
// swc accepts `static abstract` on other members (`abstract_members_erased.ts`),
// not on a constructor.
abstract class A {
  static abstract constructor()
}
function f(x: number): number {
  "use native"
  return x + 1
}

module.exports = { f, A }
