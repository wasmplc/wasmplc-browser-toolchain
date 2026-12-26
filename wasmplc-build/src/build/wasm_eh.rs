//! C setjmp/longjmp as wasm exceptions (wasmplc-toolchain/wasmplc-build/PYTHON.md §2a): how
//! every program with Python tasks is built, and what every debug build's
//! debugger stops with (wasmplc-toolchain/wasmplc-build/mpy/eh/wasm_eh_setjmp.c). Named for the
//! mechanism, not a language: today the only language VM in a build is
//! MicroPython's, but Lua, Berry, mruby and Duktape raise their errors
//! with longjmp too and would build the same way.
//!
//! MicroPython raises with C setjmp/longjmp (nlr). Compiled with
//! `-mexception-handling -mllvm -wasm-enable-sjlj`, LLVM turns each setjmp
//! into a try/catch of the tag `__c_longjmp` and each longjmp into a
//! throw (the runtime half is wasmplc-toolchain/wasmplc-build/mpy/eh/). Until 2026-12-20 this
//! was an option (`--wasm-eh`, before that `--py-eh`) and the default was
//! Binaryen's Asyncify pass, which saved and rewound the stack itself.
//! Against Asyncify a program is about half the code, a scan 20 - 70%
//! faster, and it needs a 32 KB wasm stack instead of 256 KB, because no
//! jmp_buf holds a copy of the stack; so Asyncify was dropped. The
//! controller's WAMR must run wasm exceptions: the WasmPLC fork from tag
//! WAMR-2.4.6-wasmplc.6 does in AOT (doc/aot_exception_handling.md), and
//! in its interpreter when built with `WAMR_BUILD_EXCE_HANDLING=1`
//! (doc/fast_interp_exception_handling.md), as every WasmPLC runtime is;
//! stock WAMR's fast interpreter has none.
//!
//! THE FORM OF THE EXCEPTIONS ([`ExceptionForm`]): Wasm 3.0's
//! (`try_table`, `throw_ref`, `exnref`) since 2026-12-22, the legacy one
//! (`try`, `catch`, `rethrow`, `delegate`) before, and still when a project
//! says `"exceptions": "legacy"` in its wasmplc.json or a build is given
//! `--exceptions legacy`. Toolchains will drop the legacy form; WAMR runs
//! the new one from tag WAMR-2.4.6-wasmplc.7, so a module in it is marked
//! `wasmplc.requires` `{"exceptions": "exnref"}` (wasmplc-core spec/abi.md
//! §4) and a server sends it only to a controller whose CAPS list `exnref`
//! in `artifact.exceptions`. The two give the same results at the same
//! speed (wasmplc-core spec/wamr-changes.md).
//!
//! What a build with Python does for it, all here:
//! - [`ExceptionForm::cflags`] on every translation unit;
//! - `py/vm.c` from [`split_vm`], in the build's own directory;
//! - `embed_util.c`'s `gc_collect` renamed ([`GC_COLLECT_RENAME`]), so the
//!   runtime's deferring `gc_collect` stands in its place;
//! - the wasm stack [`EH_WASM_STACK`], MicroPython's recursion limit
//!   [`EH_PY_STACK_LIMIT`] below it.

/// Which form of wasm exception handling a module is built in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExceptionForm {
    /// `try`, `catch`, `rethrow`, `delegate`: what every runtime with
    /// exceptions runs.
    Legacy,
    /// Wasm 3.0's `try_table`, `throw_ref` and `exnref`.
    Exnref,
}

impl ExceptionForm {
    /// A build's form when neither its flag nor its project says one.
    pub const DEFAULT: ExceptionForm = ExceptionForm::Exnref;

    /// The form a name says (`--exceptions`, wasmplc.json's `exceptions`).
    pub fn named(name: &str) -> Option<ExceptionForm> {
        match name {
            "legacy" => Some(ExceptionForm::Legacy),
            "exnref" => Some(ExceptionForm::Exnref),
            _ => None,
        }
    }

    /// Its name, as CAPS' `artifact.exceptions` and `wasmplc.requires` say it.
    pub fn name(self) -> &'static str {
        match self {
            ExceptionForm::Legacy => "legacy",
            ExceptionForm::Exnref => "exnref",
        }
    }

    /// The compile flags of every translation unit.
    pub fn cflags(self) -> Vec<String> {
        let mut flags = vec!["-mexception-handling", "-mllvm", "-wasm-enable-sjlj"];
        if self == ExceptionForm::Exnref {
            flags.extend(["-mllvm", "-wasm-use-legacy-eh=false"]);
        }
        flags.into_iter().map(str::to_owned).collect()
    }

    /// wasm-opt's features for a module in this form: exnref is a reference
    /// type, which binaryen refuses without them ("all used types should be
    /// allowed").
    pub fn wasm_opt_features(self) -> &'static [&'static str] {
        match self {
            ExceptionForm::Legacy => &["--enable-exception-handling"],
            ExceptionForm::Exnref => &["--enable-exception-handling", "--enable-reference-types"],
        }
    }

    /// What a module in this form asks of whatever runs it, for its
    /// `wasmplc.requires` section; None for the legacy form, which every
    /// runtime with exceptions runs.
    pub fn requires(self) -> Option<serde_json::Value> {
        match self {
            ExceptionForm::Legacy => None,
            ExceptionForm::Exnref => Some(serde_json::json!({"exceptions": "exnref"})),
        }
    }
}

/// `embed_util.c`'s own flag: its `gc_collect` becomes the one the
/// runtime calls when no Python frame is live.
pub const GC_COLLECT_RENAME: &str = "-Dgc_collect=wasmplc_gc_collect_now";

/// The wasm stack, in bytes. 217 levels of Python recursion fit it.
pub const EH_WASM_STACK: u32 = 32 * 1024;

/// MicroPython's C recursion limit (`mp_stack_set_limit`), 8 KB below the
/// stack's end: past it a program gets Python's catchable RuntimeError,
/// not a wasm stack overflow.
pub const EH_PY_STACK_LIMIT: u32 = EH_WASM_STACK - 8 * 1024;

/// One replacement that must find exactly `count` occurrences.
fn replace(text: &str, old: &str, new: &str, count: usize) -> Result<String, String> {
    let found = text.matches(old).count();
    if found != count {
        return Err(format!(
            "expected {count} of {:?}, found {found}",
            old.chars().take(70).collect::<String>()
        ));
    }
    Ok(text.replace(old, new))
}

/// MicroPython's `py/vm.c` with `mp_execute_bytecode` split in two, so the
/// setjmp (nlr_push) is not in the function that runs the bytecode loop.
///
/// WHY. With wasm exceptions a setjmp becomes a try/catch, and LLVM keeps
/// every value live where the catch re-enters the function in a stack
/// slot in linear memory, stored before every call that may raise: in the
/// bytecode loop 13 values before each of 79 calls (1,159 stores; after
/// the split 142). The loop on the ESP32-S3 went from 29.7 to 12.3 KB.
///
/// - `mp_execute_bytecode_body`: the original without nlr_push. A raise
///   from a C call unwinds out of it; RAISE() in the VM still jumps to the
///   local handler. Called with `caught` set, it starts at the exception
///   handler, as the original did after a longjmp.
/// - `mp_execute_bytecode`: nlr_push, the body, nlr_pop; on a catch, the
///   body again with the exception. `exc_sp` and `inject_exc`, volatile
///   locals of the original across the longjmp, live here.
///
/// For configurations without MICROPY_STACKLESS, threads and settrace
/// (an #error otherwise) - the release config. Each replacement must
/// match exactly, so a MicroPython whose vm.c changed fails the build
/// instead of building a different VM.
pub fn split_vm(src: &str) -> Result<String, String> {
    let head = "mp_vm_return_kind_t MICROPY_WRAP_MP_EXECUTE_BYTECODE(mp_execute_bytecode)(mp_code_state_t *code_state, volatile mp_obj_t inject_exc) {";
    let start = src
        .find(head)
        .ok_or("mp_execute_bytecode not found")?;
    let end = src[start..]
        .find("\n}\n")
        .map(|i| start + i + 3)
        .ok_or("end of mp_execute_bytecode not found")?;
    let mut body = src[start..end].to_owned();

    body = replace(
        &body,
        head,
        "static MP_NOINLINE mp_vm_return_kind_t mp_execute_bytecode_body(mp_code_state_t *code_state,\n\
         \x20   volatile mp_obj_t *p_inject_exc, mp_exc_stack_t *volatile *p_exc_sp, void *caught) {\n\
         \x20   #if MICROPY_STACKLESS || MICROPY_PY_THREAD_GIL || MICROPY_PY_SYS_SETTRACE\n\
         \x20   #error \"wasmplc split_vm: configuration not supported\"\n\
         \x20   #endif\n\
         \x20   // kept by the caller across an unwind (were volatile locals here)\n\
         \x20   #define inject_exc (*p_inject_exc)\n\
         \x20   #define exc_sp (*p_exc_sp)",
        1,
    )?;
    body = replace(
        &body,
        "    mp_exc_stack_t *volatile exc_sp = MP_CODE_STATE_EXC_SP_IDX_TO_PTR(exc_stack, code_state->exc_sp_idx); // stack grows up, exc_sp points to top of stack",
        "    if (caught == NULL) {\n\
         \x20       exc_sp = MP_CODE_STATE_EXC_SP_IDX_TO_PTR(exc_stack, code_state->exc_sp_idx); // stack grows up, exc_sp points to top of stack\n\
         \x20   }",
        1,
    )?;
    body = replace(
        &body,
        "    for (;;) {\n        nlr_buf_t nlr;\nouter_dispatch_loop:\n        if (nlr_push(&nlr) == 0) {",
        "    // only ret_val is used: the nlr_buf_t is the caller's\n\
         \x20   struct { void *ret_val; } nlr;\n\
         \x20   if (caught != NULL) {\n\
         \x20       // a C call raised and the caller caught it: handle it as the\n\
         \x20       // original did after its longjmp\n\
         \x20       nlr.ret_val = caught;\n\
         \x20       goto exception_handler;\n\
         \x20   }\n\
         \x20   for (;;) {\nouter_dispatch_loop:\n        if (1) {",
        1,
    )?;
    // The caller pops its own nlr_buf_t after the body returns.
    let pops = body.matches("nlr_pop();").count();
    if pops < 3 {
        return Err(format!("expected 3 or more nlr_pop(), found {pops}"));
    }
    body = body.replace("nlr_pop();", "/* nlr_pop() by the caller */;");
    body.truncate(body.len() - 3);
    body.push_str("\n    #undef inject_exc\n    #undef exc_sp\n}\n");

    let outer = "
mp_vm_return_kind_t MICROPY_WRAP_MP_EXECUTE_BYTECODE(mp_execute_bytecode)(mp_code_state_t *code_state, volatile mp_obj_t inject_exc) {
    // Only these live across the catch (wasmplc split_vm, wasm exceptions).
    mp_exc_stack_t *volatile exc_sp = NULL;
    void *volatile caught = NULL;
    for (;;) {
        nlr_buf_t nlr;
        if (nlr_push(&nlr) == 0) {
            mp_vm_return_kind_t ret = mp_execute_bytecode_body(code_state, &inject_exc, &exc_sp, caught);
            nlr_pop();
            return ret;
        }
        caught = nlr.ret_val;
    }
}
";
    Ok(format!("{}{body}{outer}{}", &src[..start], &src[end..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of upstream vm.c's function, reduced.
    const VM: &str = "before\n\
mp_vm_return_kind_t MICROPY_WRAP_MP_EXECUTE_BYTECODE(mp_execute_bytecode)(mp_code_state_t *code_state, volatile mp_obj_t inject_exc) {
    mp_exc_stack_t *volatile exc_sp = MP_CODE_STATE_EXC_SP_IDX_TO_PTR(exc_stack, code_state->exc_sp_idx); // stack grows up, exc_sp points to top of stack
    for (;;) {
        nlr_buf_t nlr;
outer_dispatch_loop:
        if (nlr_push(&nlr) == 0) {
            nlr_pop(); a;
            nlr_pop(); b;
            nlr_pop(); c;
        } else {
exception_handler:
            ;
        }
    }
}
after
";

    #[test]
    fn splits_into_body_and_catching_caller() {
        let out = split_vm(VM).unwrap();
        assert!(out.starts_with("before\nstatic MP_NOINLINE mp_vm_return_kind_t mp_execute_bytecode_body("));
        assert!(out.ends_with("}\nafter\n"));
        assert_eq!(out.matches("nlr_push(").count(), 1, "only the caller pushes");
        assert_eq!(out.matches("/* nlr_pop() by the caller */").count(), 3);
        assert!(out.contains("goto exception_handler;"));
        assert!(out.contains("mp_execute_bytecode_body(code_state, &inject_exc, &exc_sp, caught)"));
    }

    #[test]
    fn a_changed_vm_fails_rather_than_builds_differently() {
        let changed = VM.replace("        nlr_buf_t nlr;\n", "        nlr_buf_t nlr2;\n");
        assert!(split_vm(&changed).is_err());
        assert!(split_vm("no vm here").is_err());
    }

    #[test]
    fn same_output_as_the_prototype_script() {
        // The prototype script's output for the vendored vm.c, a file kept
        // outside this repository: WASMPLC_VM_SPLIT_EXPECTED names it, and
        // without it (as in CI) there is nothing to compare.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let vm = root.join("mpy/micropython_embed/py/vm.c");
        let Some(expected) = std::env::var_os("WASMPLC_VM_SPLIT_EXPECTED") else {
            return;
        };
        if let (Ok(src), Ok(want)) = (std::fs::read_to_string(vm), std::fs::read_to_string(expected)) {
            // The same code; two comments were reworded.
            let want = want
                .replace("\"split_vm.py: configuration", "\"wasmplc split_vm: configuration")
                .replace(
                    "live across the catch: split_vm.py, wasm exception handling.",
                    "live across the catch (wasmplc split_vm, wasm exceptions).",
                );
            assert_eq!(split_vm(&src).unwrap(), want);
        }
    }
}
