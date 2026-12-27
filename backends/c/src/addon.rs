//! Node-API glue: the exported functions of a module as a native addon that
//! Node and Bun both load (`require("./m.node")`).
//!
//! The boundary checks the declared types instead of converting: a `number`
//! parameter accepts only a JavaScript number, `boolean` only a boolean,
//! `Uint8Array` only a Uint8Array (a Buffer is one), a `.zn` integer of at
//! most 32 bits only an integral number in its range, and a 64-bit integer
//! only a BigInt in its range. Anything else throws a TypeError or
//! RangeError with `code: "ZONI_ARG"` before the function runs. Extra
//! arguments are ignored and missing ones are `undefined`, as in a
//! JavaScript call.
//!
//! A trap throws: `call depth limit exceeded` a RangeError (JavaScript's
//! class for stack exhaustion), every other trap (running out of memory
//! included, before the call or during it) an Error, both with
//! `code: "ZONI_TRAP"`. Run-time state (depth, arena, trap target) is per
//! thread, so worker threads may load the same addon; the arena keeps at
//! most one small block between calls and is freed when the environment
//! (a worker) is torn down.
//!
//! A Uint8Array is read in place only if its buffer is an unshared
//! ArrayBuffer. When the addon loads, it probes the host with a
//! SharedArrayBuffer, a growable one and a shared `WebAssembly.Memory`. Each
//! must be shown shared: the `byteLength` getter on its own prototype gives
//! its size and throws for a plain ArrayBuffer, and the built-in
//! `ArrayBuffer.prototype.byteLength` getter throws for it:
//! - if the host's `napi_is_arraybuffer` rejects all three (Node), that check
//!   alone decides;
//! - if it accepts any (Bun), each buffer must also pass the getter, captured
//!   at load, on every call;
//! - if any probe cannot be built or checked, everything is copied.
//! A function that writes to a Uint8Array parameter (`written_params`)
//! writes the caller's memory in place, and two arguments may overlap, as in
//! JavaScript. It takes no array whose buffer is shared, or not shown to be
//! unshared: that throws the TypeError of a wrong argument.
//! Any other array is copied before the call, so the function
//! sees one snapshot even if another thread writes the memory, and code
//! whose bounds checks were proved away (proofs that assume an immutable
//! slice) stays in bounds. Data pointers are taken only after every argument
//! is checked; from then on no JavaScript runs, so nothing can change,
//! detach or resize an unshared buffer, provided no other native thread
//! writes it during the call (a platform assumption, see TRUST.md).
//!
//! Exports are own data properties (`napi_define_properties`), so
//! `__proto__` is a function like any other. In the declarations, reserved
//! words are not names: such parameters get a `_`, and such functions are
//! declared under another name and exported as `export { zoni_delete as
//! delete }`.

use std::fmt::Write;

use zoni_core::ir::*;
use zoni_core::{IntTy, Ty};

use super::{cname, int_c, Addon, Emitter, Unsupported};

impl<'m> Emitter<'m> {
    /// `source` is the module before number lowering: its signatures are the
    /// JavaScript-facing ones (lowering may turn a `number` result into an
    /// integer it proved equal to it).
    pub(super) fn addon_glue(&mut self, source: &Module, out: &mut Addon) -> Result<String, Unsupported> {
        let mut d = String::from(NAPI);
        let mut register = String::new();
        writeln!(out.dts, "{DTS_HEADER}{}. Do not edit.", self.m.name.replace(['\n', '\r'], " ")).unwrap();
        // Exported names that cannot be declared directly (reserved words)
        // are declared under another name and exported under theirs.
        let exported: std::collections::HashSet<&str> = self.m.functions.iter().filter(|f| f.exported).map(|f| f.name.as_str()).collect();
        let mut aliases = vec![];
        let written = written_params(self.m);
        for (fid, f) in self.m.functions.iter().enumerate() {
            if !f.exported {
                continue;
            }
            let Some(js) = source.functions.iter().find(|g| g.exported && g.name == f.name) else {
                out.skipped.push((f.name.clone(), "it has no source signature".into()));
                continue;
            };
            match self.addon_function(f, js, &written[fid])? {
                Ok((code, sig)) => {
                    d.push_str(&code);
                    if is_reserved(&f.name) {
                        let mut alias = format!("zoni_{}", f.name);
                        while exported.contains(alias.as_str()) {
                            alias.insert(0, '_');
                        }
                        writeln!(out.dts, "declare function {alias}{sig};").unwrap();
                        aliases.push(format!("{alias} as {}", f.name));
                    } else {
                        writeln!(out.dts, "export declare function {}{sig};", f.name).unwrap();
                    }
                    // An own data property, as `exports.name = fn` would be
                    // except that it never runs a setter (`__proto__`
                    // would set the prototype).
                    let js = c_string(&f.name);
                    writeln!(
                        register,
                        "  if (napi_create_function(env, {js}, NAPI_AUTO_LENGTH, zx_{0}, NULL, &fn) != napi_ok) return NULL;\n  \
                         {{ napi_property_descriptor p = {{ {js}, NULL, NULL, NULL, NULL, fn, napi_writable | napi_enumerable | napi_configurable, NULL }};\n    \
                         if (napi_define_properties(env, exports, 1, &p) != napi_ok) return NULL; }}",
                        cname(&f.name)
                    )
                    .unwrap();
                    out.exported.push(f.name.clone());
                }
                Err(why) => out.skipped.push((f.name.clone(), why)),
            }
        }
        d.push_str(
            "ZN_NAPI_EXPORT int32_t node_api_module_get_api_version_v1(void) { return 8; }\n\
             ZN_NAPI_EXPORT napi_value napi_register_module_v1(napi_env env, napi_value exports) {\n  napi_value fn;\n  zn_napi_init(env);\n",
        );
        d.push_str(&register);
        if !aliases.is_empty() {
            writeln!(out.dts, "export {{ {} }};", aliases.join(", ")).unwrap();
        }
        d.push_str("  return exports;\n}\n");
        Ok(d)
    }

    /// The wrapper and declaration for `f`, or why it cannot cross.
    fn addon_function(&mut self, f: &Function, js: &Function, written: &std::collections::BTreeSet<usize>) -> Result<Result<(String, String), String>, Unsupported> {
        let n = f.params.len();
        if js.params.len() != n || js.params.iter().zip(&f.params).any(|(&a, &b)| js.locals[a as usize].ty != f.locals[b as usize].ty) {
            return Ok(Err("number lowering changed its parameters".into()));
        }
        let mut parse = String::new();
        // Data pointers of Uint8Arrays are taken only after every argument
        // is checked (`zn_napi_bytes_get`), so nothing a check runs can move
        // the memory of one already taken.
        let mut fetch = String::new();
        let mut frees = String::new();
        let mut args = vec![];
        let mut dparams = vec![];
        let what = c_string(&f.name);
        for (i, &p) in f.params.iter().enumerate() {
            let local = &f.locals[p as usize];
            if f.mode(i) == ParamMode::InOut {
                return Ok(Err(format!("parameter `{}` is in-out", local.name)));
            }
            let a = format!("a{i}");
            let v = format!("argv[{i}]");
            // No copies exist while the arguments are checked.
            let fail = "return NULL;";
            let ts = match &local.ty {
                Ty::F64 => {
                    writeln!(parse, "  double {a}; if (!zn_napi_number(env, {v}, &{a}, {what}, {i})) {fail}").unwrap();
                    "number"
                }
                Ty::Bool => {
                    writeln!(parse, "  bool {a}; if (!zn_napi_bool(env, {v}, &{a}, {what}, {i})) {fail}").unwrap();
                    "boolean"
                }
                Ty::Int(it) if it.bits() <= 32 => {
                    writeln!(
                        parse,
                        "  double {a}d; if (!zn_napi_small_int(env, {v}, {}.0, {}.0, &{a}d, {what}, {i})) {fail} {} {a} = ({}){a}d;",
                        it.min_value(),
                        it.max_value(),
                        int_c(*it),
                        int_c(*it)
                    )
                    .unwrap();
                    "number"
                }
                Ty::Int(it) => {
                    let (kind, ct) = if it.signed() { ("int64", "int64_t") } else { ("uint64", "uint64_t") };
                    writeln!(parse, "  {ct} {a}w; if (!zn_napi_big_{kind}(env, {v}, &{a}w, {what}, {i})) {fail} {} {a} = ({}){a}w;", int_c(*it), int_c(*it)).unwrap();
                    "bigint"
                }
                Ty::Slice(e) if **e == Ty::Int(IntTy::U8) => {
                    writeln!(parse, "  zn_slice_u8 {a}; void *{a}_copy = NULL; bool {a}_inplace; if (!zn_napi_bytes_check(env, {v}, &{a}_inplace, {what}, {i})) {fail}").unwrap();
                    if written.contains(&i) {
                        // The caller must see the writes, so no copy will do.
                        writeln!(parse, "  if (!{a}_inplace) {{ zn_napi_arg_error(env, false, {what}, {i}, \"a Uint8Array over unshared memory (the function writes to it)\"); {fail} }}").unwrap();
                    }
                    // On failure, free the copies made for earlier ones.
                    writeln!(fetch, "  if (!zn_napi_bytes_get(env, {v}, {a}_inplace, &{a}, &{a}_copy)) {{{} return NULL; }}", frees.replace('\n', "")).unwrap();
                    writeln!(frees, "  free({a}_copy);").unwrap();
                    "Uint8Array"
                }
                other => return Ok(Err(format!("parameter `{}` has type {other}, which has no JavaScript form", local.name))),
            };
            dparams.push((local.name.clone(), ts));
            args.push(a);
        }
        let Some(ret_ts) = ts_type(&js.ret) else {
            return Ok(Err(format!("its result has type {}, which has no JavaScript form", js.ret)));
        };
        let Some(convert) = napi_result(&js.ret, &f.ret, "r", 0) else {
            return Ok(Err(format!("number lowering changed its result from {} to {}", js.ret, f.ret)));
        };
        let rt = self.ty(&f.ret)?;
        let cn = cname(&f.name);
        let mut code = String::new();
        writeln!(code, "static napi_value zx_{cn}(napi_env env, napi_callback_info info) {{").unwrap();
        writeln!(code, "  size_t argc = {n}; napi_value argv[{}];", n.max(1)).unwrap();
        code.push_str("  if (napi_get_cb_info(env, info, &argc, argv, NULL, NULL) != napi_ok) return zn_napi_fail(env);\n");
        code.push_str(&parse);
        code.push_str(&fetch);
        code.push_str("  zn_depth = 0; zn_arena_reset();\n");
        writeln!(code, "  if (setjmp(zn_trap_env)) {{\n{frees}    zn_arena_reset(); zn_napi_trap(env); return NULL;\n  }}").unwrap();
        writeln!(code, "  {rt} r = zf_{cn}({});", args.join(", ")).unwrap();
        code.push_str(&frees);
        code.push_str("  napi_value out;\n");
        code.push_str(&convert);
        // The result is JavaScript's now: release the arena's large blocks.
        code.push_str("  zn_arena_reset();\n  return out;\n}\n");
        let names = ts_params(&dparams.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>());
        let params: Vec<String> = names.iter().zip(&dparams).map(|(n, (_, t))| format!("{n}: {t}")).collect();
        let sig = format!("({}): {ret_ts}", params.join(", "));
        Ok(Ok((code, sig)))
    }
}

/// The TypeScript type of a result.
fn ts_type(t: &Ty) -> Option<String> {
    Some(match t {
        Ty::F64 => "number".into(),
        Ty::Bool => "boolean".into(),
        Ty::Unit => "void".into(),
        Ty::Int(i) if i.bits() <= 32 => "number".into(),
        Ty::Int(_) => "bigint".into(),
        Ty::Vec(e) if **e == Ty::Int(IntTy::U8) => "Uint8Array".into(),
        Ty::Option(inner) if !matches!(**inner, Ty::Option(_) | Ty::Unit) => format!("{} | undefined", ts_type(inner)?),
        _ => return None,
    })
}

/// C statements that set `out` to the JavaScript form (type `js`) of `v`,
/// whose C value has type `c`: the same type, or, where number lowering
/// replaced a `number` with an integer proved equal to it, that integer
/// (which is then exactly representable as a double).
fn napi_result(js: &Ty, c: &Ty, v: &str, depth: u32) -> Option<String> {
    let set = |call: String| format!("  if ({call} != napi_ok) return zn_napi_fail(env);\n");
    Some(match (js, c) {
        (Ty::F64, Ty::F64) => set(format!("napi_create_double(env, {v}, &out)")),
        (Ty::F64, Ty::Int(_)) => set(format!("napi_create_double(env, (double){v}, &out)")),
        _ if js != c && !matches!((js, c), (Ty::Option(_), Ty::Option(_))) => return None,
        (Ty::Bool, _) => set(format!("napi_get_boolean(env, {v}, &out)")),
        (Ty::Unit, _) => set("napi_get_undefined(env, &out)".into()),
        (Ty::Int(i), _) if i.bits() <= 32 => set(format!("napi_create_double(env, (double){v}, &out)")),
        (Ty::Int(i), _) if i.signed() => set(format!("napi_create_bigint_int64(env, (int64_t){v}, &out)")),
        (Ty::Int(_), _) => set(format!("napi_create_bigint_uint64(env, (uint64_t){v}, &out)")),
        (Ty::Vec(e), _) if **e == Ty::Int(IntTy::U8) => set(format!("zn_napi_new_bytes(env, {v}.ptr, {v}.len, &out)")),
        (Ty::Option(ji), Ty::Option(ci)) if depth == 0 && !matches!(**ji, Ty::Option(_) | Ty::Unit) => {
            let some = napi_result(ji, ci, &format!("{v}.val"), depth + 1)?;
            format!("  if (!{v}.some) {{\n  {}  }} else {{\n{some}  }}\n", set("napi_get_undefined(env, &out)".into()))
        }
        _ => return None,
    })
}

/// A C string literal for an identifier (names are ASCII identifiers, `$`
/// included; anything else is escaped).
fn c_string(s: &str) -> String {
    let mut o = String::from("\"");
    for b in s.bytes() {
        match b {
            b'"' | b'\\' => {
                o.push('\\');
                o.push(b as char);
            }
            0x20..=0x7e => o.push(b as char),
            _ => o.push_str(&format!("\\{b:03o}")),
        }
    }
    o.push('"');
    o
}

/// The first line of every declaration file zoni writes (`zoni build`
/// overwrites only files that start with it).
pub const DTS_HEADER: &str = "// Generated by zoni from ";

/// Words that cannot name a function or parameter in a TypeScript module
/// (which is strict mode code): ECMAScript's reserved words, the strict and
/// module ones, and the names strict mode forbids binding.
fn is_reserved(name: &str) -> bool {
    const RESERVED: &[&str] = &[
        "await", "break", "case", "catch", "class", "const", "continue", "debugger", "default", "delete", "do", "else", "enum", "export", "extends", "false",
        "finally", "for", "function", "if", "import", "in", "instanceof", "new", "null", "return", "super", "switch", "this", "throw", "true", "try", "typeof",
        "var", "void", "while", "with", "yield", "let", "static", "implements", "interface", "package", "private", "protected", "public", "arguments", "eval",
        "undefined",
    ];
    RESERVED.contains(&name)
}

fn is_ident(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$') && !name.starts_with(|c: char| c.is_ascii_digit())
}

/// Parameter names for a declaration: the source's, except that a reserved
/// word gets a `_` appended, anything else not an identifier becomes
/// `arg<i>`, and duplicates get further `_`s.
fn ts_params(names: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for (i, &n) in names.iter().enumerate() {
        let mut p = if !is_ident(n) {
            format!("arg{i}")
        } else if is_reserved(n) {
            format!("{n}_")
        } else {
            n.to_string()
        };
        while out.contains(&p) || (p != n && names.contains(&p.as_str())) {
            p.push('_');
        }
        out.push(p);
    }
    out
}

/// Node-API declarations (the stable C ABI, version 8), so building an
/// addon needs no Node headers; `-DZN_USE_NODE_API_H` uses the real ones
/// instead (the tests compile both ways), and the boundary helpers.
const NAPI: &str = r#"
/* ---- Node-API ------------------------------------------------------------- */
#ifdef ZN_USE_NODE_API_H
#include <node_api.h>
#else
typedef struct napi_env__ *napi_env;
typedef struct napi_value__ *napi_value;
typedef struct napi_callback_info__ *napi_callback_info;
typedef enum { napi_ok = 0 } napi_status;
typedef enum {
  napi_undefined, napi_null, napi_boolean, napi_number, napi_string,
  napi_symbol, napi_object, napi_function, napi_external, napi_bigint
} napi_valuetype;
typedef enum {
  napi_int8_array, napi_uint8_array, napi_uint8_clamped_array
} napi_typedarray_type;
typedef struct napi_ref__ *napi_ref;
typedef napi_value (*napi_callback)(napi_env env, napi_callback_info info);
typedef void (*napi_finalize)(napi_env env, void *data, void *hint);
typedef void (*napi_cleanup_hook)(void *arg);
typedef enum { napi_default = 0, napi_writable = 1, napi_enumerable = 2, napi_configurable = 4 } napi_property_attributes;
typedef struct {
  const char *utf8name;
  napi_value name;
  napi_callback method;
  napi_callback getter;
  napi_callback setter;
  napi_value value;
  napi_property_attributes attributes;
  void *data;
} napi_property_descriptor;
#define NAPI_AUTO_LENGTH SIZE_MAX
#endif
/* With ZN_CHECK_DECLS and the real header, these must be compatible
 * redeclarations, and the asserts below hold: the tests check both. */
#if !defined(ZN_USE_NODE_API_H) || defined(ZN_CHECK_DECLS)
napi_status napi_get_cb_info(napi_env, napi_callback_info, size_t *, napi_value *, napi_value *, void **);
napi_status napi_typeof(napi_env, napi_value, napi_valuetype *);
napi_status napi_get_value_double(napi_env, napi_value, double *);
napi_status napi_get_value_bool(napi_env, napi_value, bool *);
napi_status napi_get_value_bigint_int64(napi_env, napi_value, int64_t *, bool *);
napi_status napi_get_value_bigint_uint64(napi_env, napi_value, uint64_t *, bool *);
napi_status napi_is_typedarray(napi_env, napi_value, bool *);
napi_status napi_get_typedarray_info(napi_env, napi_value, napi_typedarray_type *, size_t *, void **, napi_value *, size_t *);
napi_status napi_is_arraybuffer(napi_env, napi_value, bool *);
napi_status napi_create_double(napi_env, double, napi_value *);
napi_status napi_get_boolean(napi_env, bool, napi_value *);
napi_status napi_get_undefined(napi_env, napi_value *);
napi_status napi_create_bigint_int64(napi_env, int64_t, napi_value *);
napi_status napi_create_bigint_uint64(napi_env, uint64_t, napi_value *);
napi_status napi_create_arraybuffer(napi_env, size_t, void **, napi_value *);
napi_status napi_create_typedarray(napi_env, napi_typedarray_type, size_t, napi_value, size_t, napi_value *);
napi_status napi_throw_error(napi_env, const char *, const char *);
napi_status napi_throw_type_error(napi_env, const char *, const char *);
napi_status napi_throw_range_error(napi_env, const char *, const char *);
napi_status napi_is_exception_pending(napi_env, bool *);
napi_status napi_create_function(napi_env, const char *, size_t, napi_callback, void *, napi_value *);
napi_status napi_define_properties(napi_env, napi_value, size_t, const napi_property_descriptor *);
napi_status napi_get_global(napi_env, napi_value *);
napi_status napi_get_named_property(napi_env, napi_value, const char *, napi_value *);
napi_status napi_set_named_property(napi_env, napi_value, const char *, napi_value);
napi_status napi_create_object(napi_env, napi_value *);
napi_status napi_create_uint32(napi_env, uint32_t, napi_value *);
napi_status napi_get_prototype(napi_env, napi_value, napi_value *);
napi_status napi_create_string_utf8(napi_env, const char *, size_t, napi_value *);
napi_status napi_call_function(napi_env, napi_value, napi_value, size_t, const napi_value *, napi_value *);
napi_status napi_new_instance(napi_env, napi_value, size_t, const napi_value *, napi_value *);
napi_status napi_get_and_clear_last_exception(napi_env, napi_value *);
napi_status napi_create_reference(napi_env, napi_value, uint32_t, napi_ref *);
napi_status napi_delete_reference(napi_env, napi_ref);
napi_status napi_get_reference_value(napi_env, napi_ref, napi_value *);
napi_status napi_set_instance_data(napi_env, void *, napi_finalize, void *);
napi_status napi_get_instance_data(napi_env, void **);
napi_status napi_add_env_cleanup_hook(napi_env, napi_cleanup_hook, void *);
#endif
#ifdef ZN_CHECK_DECLS
_Static_assert(napi_ok == 0 && napi_undefined == 0 && napi_boolean == 2 && napi_number == 3 && napi_bigint == 9, "Node-API value types");
_Static_assert(napi_int8_array == 0 && napi_uint8_array == 1 && napi_uint8_clamped_array == 2, "Node-API typed array types");
_Static_assert(NAPI_AUTO_LENGTH == SIZE_MAX, "NAPI_AUTO_LENGTH");
_Static_assert(napi_writable == 1 && napi_enumerable == 2 && napi_configurable == 4, "Node-API property attributes");
_Static_assert(napi_object == 6 && napi_function == 7, "Node-API value types");
_Static_assert(sizeof(napi_property_descriptor) == 8 * sizeof(void *) && offsetof(napi_property_descriptor, value) == 5 * sizeof(void *)
  && offsetof(napi_property_descriptor, attributes) == 6 * sizeof(void *) && offsetof(napi_property_descriptor, data) == 7 * sizeof(void *), "napi_property_descriptor");
#endif
#define ZN_NAPI_EXPORT __attribute__((visibility("default")))

/* A Node-API call failed: make sure an exception is pending. */
static napi_value zn_napi_fail(napi_env env) {
  bool pending = false;
  napi_is_exception_pending(env, &pending);
  if (!pending) napi_throw_error(env, NULL, "zoni: a Node-API call failed");
  return NULL;
}

static void zn_napi_arg_error(napi_env env, bool range, const char *fn, int i, const char *want) {
  char msg[256];
  snprintf(msg, sizeof msg, "%s: argument %d must be %s", fn, i + 1, want);
  if (range) napi_throw_range_error(env, "ZONI_ARG", msg);
  else napi_throw_type_error(env, "ZONI_ARG", msg);
}

static bool zn_napi_is(napi_env env, napi_value v, napi_valuetype want) {
  napi_valuetype t;
  return napi_typeof(env, v, &t) == napi_ok && t == want;
}

static bool zn_napi_number(napi_env env, napi_value v, double *out, const char *fn, int i) {
  if (!zn_napi_is(env, v, napi_number)) { zn_napi_arg_error(env, false, fn, i, "a number"); return false; }
  if (napi_get_value_double(env, v, out) != napi_ok) { zn_napi_fail(env); return false; }
  return true;
}

static bool zn_napi_bool(napi_env env, napi_value v, bool *out, const char *fn, int i) {
  if (!zn_napi_is(env, v, napi_boolean)) { zn_napi_arg_error(env, false, fn, i, "a boolean"); return false; }
  if (napi_get_value_bool(env, v, out) != napi_ok) { zn_napi_fail(env); return false; }
  return true;
}

/* An integer of at most 32 bits: an integral number in [lo, hi]. -0 is 0. */
static bool zn_napi_small_int(napi_env env, napi_value v, double lo, double hi, double *out, const char *fn, int i) {
  if (!zn_napi_number(env, v, out, fn, i)) return false;
  if (!(*out >= lo && *out <= hi) || trunc(*out) != *out) {
    char want[96];
    snprintf(want, sizeof want, "an integer in [%.0f, %.0f]", lo, hi);
    zn_napi_arg_error(env, true, fn, i, want);
    return false;
  }
  return true;
}

static bool zn_napi_big_int64(napi_env env, napi_value v, int64_t *out, const char *fn, int i) {
  bool lossless = false;
  if (!zn_napi_is(env, v, napi_bigint)) { zn_napi_arg_error(env, false, fn, i, "a bigint"); return false; }
  if (napi_get_value_bigint_int64(env, v, out, &lossless) != napi_ok) { zn_napi_fail(env); return false; }
  if (!lossless) { zn_napi_arg_error(env, true, fn, i, "a bigint in the signed 64-bit range"); return false; }
  return true;
}

static bool zn_napi_big_uint64(napi_env env, napi_value v, uint64_t *out, const char *fn, int i) {
  bool lossless = false;
  if (!zn_napi_is(env, v, napi_bigint)) { zn_napi_arg_error(env, false, fn, i, "a bigint"); return false; }
  if (napi_get_value_bigint_uint64(env, v, out, &lossless) != napi_ok) { zn_napi_fail(env); return false; }
  if (!lossless) { zn_napi_arg_error(env, true, fn, i, "a bigint in the unsigned 64-bit range"); return false; }
  return true;
}

/* Per environment (the main thread and each worker), decided when the
 * addon loads: how a buffer is shown to be unshared. */
enum { ZN_COPY_ALL = 0, ZN_HOST_CHECK = 1, ZN_GETTER_CHECK = 2 };
typedef struct { int mode; napi_ref getter; } zn_napi_state;

static void zn_napi_state_free(napi_env env, void *data, void *hint) {
  zn_napi_state *st = data;
  (void)hint;
  if (st->getter) napi_delete_reference(env, st->getter);
  free(st);
}

/* The environment is going away (a worker exits): free this thread's arena. */
static void zn_napi_cleanup(void *arg) {
  (void)arg;
  zn_arena_release(true);
}

static void zn_napi_clear(napi_env env) {
  bool pending = false;
  napi_value e;
  if (napi_is_exception_pending(env, &pending) == napi_ok && pending) napi_get_and_clear_last_exception(env, &e);
}

/* The built-in `ArrayBuffer.prototype.byteLength` getter, if it behaves as
 * the built-in on an unshared buffer; NULL otherwise. Takes
 * ArrayBuffer.prototype from a fresh buffer, not from the global
 * `ArrayBuffer`. It throws for any shared buffer (ECMA-262's brand check). */
static napi_value zn_napi_byte_length_getter(napi_env env, napi_value global) {
  napi_value ab, proto, object, gopd, key, desc, get, r;
  void *d;
  double n = 0;
  if (napi_create_arraybuffer(env, 24, &d, &ab) != napi_ok || napi_get_prototype(env, ab, &proto) != napi_ok) return NULL;
  if (napi_get_named_property(env, global, "Object", &object) != napi_ok) return NULL;
  if (napi_get_named_property(env, object, "getOwnPropertyDescriptor", &gopd) != napi_ok) return NULL;
  if (napi_create_string_utf8(env, "byteLength", NAPI_AUTO_LENGTH, &key) != napi_ok) return NULL;
  napi_value args[2] = { proto, key };
  if (napi_call_function(env, object, gopd, 2, args, &desc) != napi_ok || !zn_napi_is(env, desc, napi_object)) return NULL;
  if (napi_get_named_property(env, desc, "get", &get) != napi_ok || !zn_napi_is(env, get, napi_function)) return NULL;
  if (napi_call_function(env, ab, get, 0, NULL, &r) != napi_ok || !zn_napi_is(env, r, napi_number) || napi_get_value_double(env, r, &n) != napi_ok || n != 24) return NULL;
  bool plain = false;
  if (napi_is_arraybuffer(env, ab, &plain) != napi_ok || !plain) return NULL;
  return get;
}

/* The `byteLength` getter on the prototype of `v`, or NULL. */
static napi_value zn_napi_proto_getter(napi_env env, napi_value v) {
  napi_value global, object, gopd, proto, key, desc, get;
  if (napi_get_global(env, &global) != napi_ok || napi_get_named_property(env, global, "Object", &object) != napi_ok) return NULL;
  if (napi_get_named_property(env, object, "getOwnPropertyDescriptor", &gopd) != napi_ok) return NULL;
  if (napi_get_prototype(env, v, &proto) != napi_ok || napi_create_string_utf8(env, "byteLength", NAPI_AUTO_LENGTH, &key) != napi_ok) return NULL;
  napi_value args[2] = { proto, key };
  if (napi_call_function(env, object, gopd, 2, args, &desc) != napi_ok || !zn_napi_is(env, desc, napi_object)) return NULL;
  if (napi_get_named_property(env, desc, "get", &get) != napi_ok || !zn_napi_is(env, get, napi_function)) return NULL;
  return get;
}

/* For a probe that should be shared memory of `size` bytes: -1 if it is not
 * shown to be shared, else whether this host's napi_is_arraybuffer accepts
 * it (1) or rejects it (0). Shown shared means, positively, that the
 * `byteLength` getter on its own prototype returns `size` for it and throws
 * for a plain ArrayBuffer (the SharedArrayBuffer getter's brand check), and,
 * negatively, that the ArrayBuffer getter `get` throws for it. A forged
 * probe therefore needs a forged getter too (TRUST.md). */
static int zn_napi_probe(napi_env env, napi_value get, napi_value probe, double size) {
  napi_value r, own, plain_ab;
  void *d;
  double n = -1;
  bool plain = true;
  if (napi_call_function(env, probe, get, 0, NULL, &r) == napi_ok) return -1;
  zn_napi_clear(env);
  if (!(own = zn_napi_proto_getter(env, probe))) return -1;
  if (napi_call_function(env, probe, own, 0, NULL, &r) != napi_ok || !zn_napi_is(env, r, napi_number) || napi_get_value_double(env, r, &n) != napi_ok || n != size) return -1;
  if (napi_create_arraybuffer(env, 8, &d, &plain_ab) != napi_ok) return -1;
  if (napi_call_function(env, plain_ab, own, 0, NULL, &r) == napi_ok) return -1;
  zn_napi_clear(env);
  if (napi_is_arraybuffer(env, probe, &plain) != napi_ok) return -1;
  return plain ? 1 : 0;
}

/* Probe a SharedArrayBuffer, a growable one and a shared WebAssembly.Memory's
 * buffer. ZN_HOST_CHECK if napi_is_arraybuffer rejects all three,
 * ZN_GETTER_CHECK (with *get) if it accepts any, ZN_COPY_ALL on any failure. */
static int zn_napi_host_mode(napi_env env, napi_value *get) {
  napi_value global, sab_ctor, sab, eight, opts, max, gsab, wasm, mem_ctor, mopts, one, yes, mem, mbuf;
  if (napi_get_global(env, &global) != napi_ok) return ZN_COPY_ALL;
  if (!(*get = zn_napi_byte_length_getter(env, global))) return ZN_COPY_ALL;
  if (napi_get_named_property(env, global, "SharedArrayBuffer", &sab_ctor) != napi_ok || !zn_napi_is(env, sab_ctor, napi_function)) return ZN_COPY_ALL;
  if (napi_create_double(env, 8, &eight) != napi_ok || napi_new_instance(env, sab_ctor, 1, &eight, &sab) != napi_ok) return ZN_COPY_ALL;
  if (napi_create_object(env, &opts) != napi_ok || napi_create_double(env, 16, &max) != napi_ok) return ZN_COPY_ALL;
  if (napi_set_named_property(env, opts, "maxByteLength", max) != napi_ok) return ZN_COPY_ALL;
  napi_value gargs[2] = { eight, opts };
  if (napi_new_instance(env, sab_ctor, 2, gargs, &gsab) != napi_ok) return ZN_COPY_ALL;
  if (napi_get_named_property(env, global, "WebAssembly", &wasm) != napi_ok || !zn_napi_is(env, wasm, napi_object)) return ZN_COPY_ALL;
  if (napi_get_named_property(env, wasm, "Memory", &mem_ctor) != napi_ok || !zn_napi_is(env, mem_ctor, napi_function)) return ZN_COPY_ALL;
  if (napi_create_object(env, &mopts) != napi_ok || napi_create_uint32(env, 1, &one) != napi_ok || napi_get_boolean(env, true, &yes) != napi_ok) return ZN_COPY_ALL;
  if (napi_set_named_property(env, mopts, "initial", one) != napi_ok || napi_set_named_property(env, mopts, "maximum", one) != napi_ok || napi_set_named_property(env, mopts, "shared", yes) != napi_ok) return ZN_COPY_ALL;
  if (napi_new_instance(env, mem_ctor, 1, &mopts, &mem) != napi_ok || napi_get_named_property(env, mem, "buffer", &mbuf) != napi_ok) return ZN_COPY_ALL;
  int a = zn_napi_probe(env, *get, sab, 8), b = zn_napi_probe(env, *get, gsab, 8), c = zn_napi_probe(env, *get, mbuf, 65536);
  if (a < 0 || b < 0 || c < 0) return ZN_COPY_ALL;
  return a || b || c ? ZN_GETTER_CHECK : ZN_HOST_CHECK;
}

/* When the addon loads in an environment. Nothing here can fail the load:
 * on any doubt, every Uint8Array is copied. */
static void zn_napi_init(napi_env env) {
  zn_napi_state *st = calloc(1, sizeof *st);
  if (!st) return;
  /* `st` as the argument keeps (hook, arg) unique if the addon is loaded
   * twice in one environment. */
  napi_add_env_cleanup_hook(env, zn_napi_cleanup, st);
  napi_value get = NULL;
  st->mode = zn_napi_host_mode(env, &get);
  zn_napi_clear(env);
  if (st->mode == ZN_GETTER_CHECK && napi_create_reference(env, get, 1, &st->getter) != napi_ok) {
    st->getter = NULL;
    st->mode = ZN_COPY_ALL;
  }
  if (napi_set_instance_data(env, st, zn_napi_state_free, NULL) != napi_ok) {
    /* The hook still refers to `st` (only as a key): keep it, copying. */
    if (st->getter) napi_delete_reference(env, st->getter);
    st->getter = NULL;
    st->mode = ZN_COPY_ALL;
  }
  zn_napi_clear(env);
}

/* Whether `buf` (a typed array's buffer) is an unshared ArrayBuffer that may
 * be read in place, by the mode chosen at load. Under ZN_GETTER_CHECK the
 * getter is the one checked at load as the built-in (TRUST.md: the built-ins
 * are assumed intact when the addon loads). */
static bool zn_napi_unshared(napi_env env, napi_value buf) {
  bool plain = false;
  zn_napi_state *st = NULL;
  napi_value get, r;
  if (napi_get_instance_data(env, (void **)&st) != napi_ok || !st || st->mode == ZN_COPY_ALL) return false;
  if (napi_is_arraybuffer(env, buf, &plain) != napi_ok || !plain) return false;
  if (st->mode == ZN_HOST_CHECK) return true;
  if (!st->getter || napi_get_reference_value(env, st->getter, &get) != napi_ok || !get) return false;
  if (napi_call_function(env, buf, get, 0, NULL, &r) != napi_ok) { zn_napi_clear(env); return false; }
  return true;
}

/* Out of memory before or during a call: the same exception either way. */
static void zn_napi_trap(napi_env env);
static void zn_napi_oom(napi_env env) {
  zn_trap_kind = ZN_OOM;
  zn_napi_trap(env);
}

/* First phase for a Uint8Array argument: check its type and decide whether
 * its memory may be read in place (*inplace). Shared memory never is: it is
 * copied, so the call reads one snapshot even while another thread writes,
 * and code whose checks were proved away sees an immutable slice. */
static bool zn_napi_bytes_check(napi_env env, napi_value v, bool *inplace, const char *fn, int i) {
  bool is = false;
  napi_typedarray_type t;
  size_t len, off;
  void *data;
  napi_value buf;
  if (napi_is_typedarray(env, v, &is) != napi_ok || !is) { zn_napi_arg_error(env, false, fn, i, "a Uint8Array"); return false; }
  if (napi_get_typedarray_info(env, v, &t, &len, &data, &buf, &off) != napi_ok) { zn_napi_fail(env); return false; }
  if (t != napi_uint8_array) { zn_napi_arg_error(env, false, fn, i, "a Uint8Array"); return false; }
  *inplace = zn_napi_unshared(env, buf);
  return true;
}

/* Second phase, once every argument is checked (no JavaScript runs from
 * here to the end of the call): the bytes, in place or copied into *copy
 * (freed by the caller). */
static bool zn_napi_bytes_get(napi_env env, napi_value v, bool inplace, zn_slice_u8 *out, void **copy) {
  static const uint8_t empty[1];
  napi_typedarray_type t;
  size_t len, off;
  void *data;
  napi_value buf;
  if (napi_get_typedarray_info(env, v, &t, &len, &data, &buf, &off) != napi_ok) { zn_napi_fail(env); return false; }
  if (len == 0 || !data) { out->ptr = empty; out->len = 0; return true; }
  if (!inplace) {
    *copy = malloc(len);
    if (!*copy) { zn_napi_oom(env); return false; }
    memcpy(*copy, data, len);
    data = *copy;
  }
  out->ptr = data;
  out->len = len;
  return true;
}

/* A fresh Uint8Array holding a copy of [p, p + n). */
static napi_status zn_napi_new_bytes(napi_env env, const uint8_t *p, size_t n, napi_value *out) {
  void *data;
  napi_value buf;
  napi_status s = napi_create_arraybuffer(env, n, &data, &buf);
  if (s != napi_ok) return s;
  if (n) memcpy(data, p, n);
  return napi_create_typedarray(env, napi_uint8_array, n, buf, 0, out);
}

static void zn_napi_trap(napi_env env) {
  char msg[160];
  snprintf(msg, sizeof msg, "zoni trap: %s", zn_trap_kind);
  if (strcmp(zn_trap_kind, ZN_STACK) == 0) napi_throw_range_error(env, "ZONI_TRAP", msg);
  else napi_throw_error(env, "ZONI_TRAP", msg);
}

"#;
