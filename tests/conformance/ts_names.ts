// Two names with the same identifier characters (fourth review): the
// generated functions must not collide.
export function a$(n: number): number {
  "use native"
  return n + 1
}

export function a_(n: number): number {
  "use native"
  return n + 2
}
