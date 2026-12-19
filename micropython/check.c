// MicroPython's compiler as a checker only: lex, parse and compile one file
// exactly as mpy-cross does (the same errors, the same lines), and write
// nothing. Usage: check <file.py>; exit 0 when it compiles, 1 with the
// error on stderr, 2 for a wrong call.
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
#include "py/compile.h"
#include "py/gc.h"
#include "py/persistentcode.h"
#include "py/runtime.h"
#include "py/stackctrl.h"
#include "py/builtin.h"

static void stderr_strn(void *env, const char *str, size_t len) {
    (void)env;
    ssize_t n = write(STDERR_FILENO, str, len);
    (void)n;
}
static const mp_print_t stderr_print = {NULL, stderr_strn};
// referenced by the core; nothing here prints to stdout
const mp_print_t mp_stdout_print = {NULL, stderr_strn};

static int check(const char *file) {
    nlr_buf_t nlr;
    if (nlr_push(&nlr) == 0) {
        mp_lexer_t *lex = mp_lexer_new_from_file(qstr_from_str(file));
        qstr source_name = lex->source_name;
        mp_parse_tree_t tree = mp_parse(lex, MP_PARSE_FILE_INPUT);
        mp_compiled_module_t cm;
        cm.context = m_new_obj(mp_module_context_t);
        mp_compile_to_raw_code(&tree, source_name, false, &cm);
        nlr_pop();
        return 0;
    }
    mp_obj_print_exception(&stderr_print, (mp_obj_t)nlr.ret_val);
    return 1;
}

static int main_(int argc, char **argv) {
    if (argc != 2) {
        fprintf(stderr, "usage: check <file.py>\n");
        return 2;
    }
    size_t heap_size = 1024 * 1024;
    char *heap = malloc(heap_size);
    gc_init(heap, heap + heap_size);
    mp_init();
    // the build's configuration: bytecode, no native code
    mp_dynamic_compiler.small_int_bits = 31;
    mp_dynamic_compiler.native_arch = MP_NATIVE_ARCH_NONE;
    mp_dynamic_compiler.nlr_buf_num_regs = 0;
    mp_dynamic_compiler.backend_options = NULL;
    #if MICROPY_ENABLE_SOURCE_LINE
    mp_dynamic_compiler.include_source_lines = true;
    #endif
    return check(argv[1]);
}

int main(int argc, char **argv) {
    mp_cstack_init_with_sp_here(40000 * (sizeof(void *) / 4));
    return main_(argc, argv);
}

mp_import_stat_t mp_import_stat(const char *path) {
    (void)path;
    return MP_IMPORT_STAT_NO_EXIST;
}

void nlr_jump_fail(void *val) {
    fprintf(stderr, "FATAL: uncaught NLR %p\n", val);
    exit(1);
}
