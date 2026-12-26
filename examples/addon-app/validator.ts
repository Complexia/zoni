// The JSON validator this app uses: the native addon that `zoni build`
// compiles from ../json/json.ts (see zoni.toml), or, when the addon is
// absent, that same TypeScript module run by the JavaScript engine.
//
// Both have one interface, so callers never know which one they got,
// except through `engine`.
//
// ZONI_ENGINE=native|typescript|auto (default auto) chooses: `native` fails
// if the addon cannot be loaded, `typescript` never loads it.

import { createRequire } from "node:module"
import { existsSync } from "node:fs"
import { fileURLToPath } from "node:url"
import * as typescript from "../json/json.ts"

export interface Validator {
  /** Exactly one RFC 8259 JSON text, in well-formed UTF-8, nested at most 256 deep. */
  validateJson(data: Uint8Array): boolean
  /** The deepest nesting (0 for a scalar), or -1 if `data` is not valid. */
  jsonDepth(data: Uint8Array): number
}

export type Engine = "native" | "typescript"
export type Choice = Engine | "auto"

export const ADDON_PATH = fileURLToPath(new URL("./build/json.node", import.meta.url))

export const fallback: Validator = typescript

/** The native addon. Throws if it is missing or does not load. */
export function loadNative(path: string = ADDON_PATH): Validator {
  if (!existsSync(path)) {
    throw new Error(`no addon at ${path}: run \`zoni build\` in examples/addon-app`)
  }
  const addon = createRequire(import.meta.url)(path) as Validator
  if (typeof addon.validateJson !== "function" || typeof addon.jsonDepth !== "function") {
    throw new Error(`${path} does not export validateJson and jsonDepth`)
  }
  return addon
}

export function choose(choice: Choice = envChoice()): { engine: Engine; validator: Validator } {
  if (choice === "typescript") return { engine: "typescript", validator: fallback }
  if (choice === "native") return { engine: "native", validator: loadNative() }
  if (!existsSync(ADDON_PATH)) return { engine: "typescript", validator: fallback }
  try {
    return { engine: "native", validator: loadNative() }
  } catch (e) {
    // Present but unloadable (built for another platform, say): say so,
    // and keep working.
    console.error(`warning: ${(e as Error).message}; using the TypeScript validator`)
    return { engine: "typescript", validator: fallback }
  }
}

function envChoice(): Choice {
  const v = process.env.ZONI_ENGINE ?? "auto"
  if (v === "auto" || v === "native" || v === "typescript") return v
  throw new Error(`ZONI_ENGINE must be auto, native or typescript, not ${JSON.stringify(v)}`)
}
