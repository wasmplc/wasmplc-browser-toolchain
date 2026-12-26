//! argparse's help and usage texts for wasmplc-build's parsers, as argparse
//! formats them at 80 columns. Generated from build.py by the port; the
//! program is named wasmplc-build since 2026-12-18, its usage lines wrapped
//! again by argparse's rule for the longer name.

pub(super) const TOP_HELP: &str = r#"usage: wasmplc-build [-h]
                     {spec,st,toolchain,configuration,aot,aot-targets} ...

wasmplc-build - the toolchain's pipeline: variables + scan logic -> a real
ABI-conformant wasm32 module. Two subcommands, two sources of that logic:

    wasmplc-build spec SPEC.json LOGIC.c [LOGIC2.c ...] -o OUT.wasm
        Hand-written C, shaped like matiec output, against a hand-written
        JSON variable spec (modkit's gen_layout). The stand-in used before
        matiec was wired in - still useful without matiec installed.

    wasmplc-build st SOURCE.st -o OUT.wasm [--iecf-bin PATH/to/iecf]
        Real ST source, compiled by an IEC compiler - an external binary
        (wasmplc-toolchain/wasmplc-build/IECF.md, wasmplc-toolchain/wasmplc-build/MATIEC.md) - into the same
        ABI-conformant module. `--compiler` / WASMPLC_COMPILER chooses it:
        iecf unless said (`--iecf-bin` / WASMPLC_IECF_BIN, through
        iecf_glue.c), or matiec (`--matiec-bin`/`--matiec-lib` /
        WASMPLC_MATIEC_DIR, through matiec_glue.c);
        wasmplc-core/spec/abi-revision.md §11. What is around it, before and
        after, is the same for both.

Both paths converge on the same wasm_sections custom-section injection,
so anything downstream (wasmplc-runtime-linux/scan_engine, server/) can't tell
which one produced a given module.

positional arguments:
  {spec,st,toolchain,configuration,aot,aot-targets}
    spec                hand-written JSON spec + C logic (no matiec needed)
    st                  real ST source, compiled by matiec or iecf
    toolchain           the configured compiler, its version and what it can
                        do, as JSON
    configuration       the CONFIGURATION a build generates, as JSON - for a
                        check beside the project's files
    aot                 a module compiled ahead of time by wamrc, for a
                        target, as a build's --aot does
    aot-targets         the AOT targets and their wamrc flags, as JSON

options:
  -h, --help            show this help message and exit
"#;

pub(super) const TOP_USAGE: &str = r#"usage: wasmplc-build [-h]
                     {spec,st,toolchain,configuration,aot,aot-targets} ...
"#;

pub(super) const SPEC_HELP: &str = r#"usage: wasmplc-build spec [-h] -o OUT [--aot]
                          [--aot-target {esp32s3,host,rp2040,stm32f7_fpu,stm32f7_vfp}]
                          spec logic [logic ...]

positional arguments:
  spec
  logic

options:
  -h, --help            show this help message and exit
  -o OUT, --out OUT
  --aot
  --aot-target {esp32s3,host,rp2040,stm32f7_fpu,stm32f7_vfp}
                        which device the .aot is for (default: this one)
"#;

pub(super) const SPEC_USAGE: &str = r#"usage: wasmplc-build spec [-h] -o OUT [--aot]
                          [--aot-target {esp32s3,host,rp2040,stm32f7_fpu,stm32f7_vfp}]
                          spec logic [logic ...]
"#;

pub(super) const ST_HELP: &str = r#"usage: wasmplc-build st [-h] -o OUT [--compiler {matiec,iecf}]
                        [--matiec-bin MATIEC_BIN] [--matiec-lib MATIEC_LIB]
                        [--iecf-bin IECF_BIN] [--iecf-extension NAME]
                        [--io-map IO_MAP] [--globals GLOBALS]
                        [--config CONFIG] [--controllers-dir CONTROLLERS_DIR]
                        [--name NAME] [--version VERSION] [--aot]
                        [--aot-target {esp32s3,host,rp2040,stm32f7_fpu,stm32f7_vfp}]
                        [--py PY] [--py-heap-kb PY_HEAP_KB] [--py-debug]
                        [--source-map SOURCE_MAP]
                        [--exceptions {legacy,exnref}]
                        source

positional arguments:
  source

options:
  -h, --help            show this help message and exit
  -o OUT, --out OUT
  --compiler {matiec,iecf}
                        the IEC compiler (default: $WASMPLC_COMPILER, else
                        iecf) - wasmplc-core/spec/abi-revision.md §11
  --matiec-bin MATIEC_BIN
                        path to iec2c (default: $WASMPLC_MATIEC_BIN)
  --matiec-lib MATIEC_LIB
                        path to matiec's lib/ dir (default:
                        $WASMPLC_MATIEC_LIB)
  --iecf-bin IECF_BIN   path to iecf (default: $WASMPLC_IECF_BIN, else `iecf`
                        on the PATH)
  --iecf-extension NAME
                        an iecf extension or pack to switch on, e.g. codesys;
                        repeatable (default: $WASMPLC_IECF_EXTENSIONS, else
                        none) - iecf's docs/extensions.md
  --io-map IO_MAP       io_map.json - I/O topology (wasmplc-core/spec/abi.md
                        §5b)
  --globals GLOBALS     globals.gvl - the project's plain VAR_GLOBAL blocks,
                        put into the CONFIGURATION with a VAR_EXTERNAL in
                        every POU that uses one (spec/io-tags.md §7)
  --config CONFIG       wasmplc.json (or a bare config object) - structured
                        task model; the CONFIGURATION block is generated from
                        it (spec/task-config.md). Omit, or pass a file with no
                        'config', to keep a hand-written CONFIGURATION in
                        source.
  --controllers-dir CONTROLLERS_DIR
                        a directory of controller descriptors - for the
                        device-free half of the capability check (spec/API.md
                        §2). NO DEFAULT, on purpose: the catalog lives in the
                        engineering server's database (spec/catalog-editing.md
                        §8), which passes the one descriptor a build needs. A
                        checkout can pass `catalog/controllers` to get the
                        same check back.
  --name NAME           identity name (default: source filename)
  --version VERSION
  --aot
  --aot-target {esp32s3,host,rp2040,stm32f7_fpu,stm32f7_vfp}
                        which device the .aot is for (default: this one)
  --py PY               Python task file (repeatable) - scheduled by the
                        --config task whose instance pou names the file
                        (spec/languages.md §4)
  --py-heap-kb PY_HEAP_KB
                        MicroPython heap size in KB (default 48 - the GC pause
                        bound is linear in this, spec/languages.md §2.1)
  --py-debug, --debug   statement-level debug build, with pause/resume
                        exports. With Python tasks, Python's statements stop
                        (settrace VM hooks; needs the debug embed tree - `make
                        -C wasmplc-toolchain/wasmplc-build/mpy/debug MPY_DIR=...`); without, the ST
                        files' do, with iecf (wasmplc-toolchain/wasmplc-build/IECF.md).
  --source-map SOURCE_MAP
                        JSON, [[name, first line, line count], ...]: which
                        lines of SOURCE are which of the user's files - the
                        build service joins a project into one. A breakpoint
                        is then said in the user's file.
  --exceptions {legacy,exnref}
                        the form of the wasm exceptions a module with Python
                        tasks, or a debug build, raises: exnref (Wasm 3.0's
                        try_table, the default) or legacy, for a controller
                        whose firmware predates WAMR-2.4.6-wasmplc.7. Over
                        the project's "exceptions" (wasmplc.json).
"#;

pub(super) const ST_USAGE: &str = r#"usage: wasmplc-build st [-h] -o OUT [--compiler {matiec,iecf}]
                        [--matiec-bin MATIEC_BIN] [--matiec-lib MATIEC_LIB]
                        [--iecf-bin IECF_BIN] [--iecf-extension NAME]
                        [--io-map IO_MAP] [--globals GLOBALS]
                        [--config CONFIG] [--controllers-dir CONTROLLERS_DIR]
                        [--name NAME] [--version VERSION] [--aot]
                        [--aot-target {esp32s3,host,rp2040,stm32f7_fpu,stm32f7_vfp}]
                        [--py PY] [--py-heap-kb PY_HEAP_KB] [--py-debug]
                        [--source-map SOURCE_MAP]
                        [--exceptions {legacy,exnref}]
                        source
"#;

pub(super) const TOOLCHAIN_HELP: &str = r#"usage: wasmplc-build toolchain [-h] [--compiler {matiec,iecf}]
                               [--matiec-bin MATIEC_BIN]
                               [--matiec-lib MATIEC_LIB] [--iecf-bin IECF_BIN]
                               [--iecf-extension NAME]

options:
  -h, --help            show this help message and exit
  --compiler {matiec,iecf}
  --matiec-bin MATIEC_BIN
  --matiec-lib MATIEC_LIB
  --iecf-bin IECF_BIN
  --iecf-extension NAME
"#;

pub(super) const TOOLCHAIN_USAGE: &str = r#"usage: wasmplc-build toolchain [-h] [--compiler {matiec,iecf}]
                               [--matiec-bin MATIEC_BIN]
                               [--matiec-lib MATIEC_LIB] [--iecf-bin IECF_BIN]
                               [--iecf-extension NAME]
"#;

pub(super) const CONFIGURATION_HELP: &str = r#"usage: wasmplc-build configuration [-h] [--config CONFIG] [--io-map IO_MAP]
                                   [--globals GLOBALS] [--py-name PY_NAME]

options:
  -h, --help         show this help message and exit
  --config CONFIG    wasmplc.json - the task model
  --io-map IO_MAP    io_map.json
  --globals GLOBALS  globals.gvl
  --py-name PY_NAME  a Python task file's name; its instance is left out.
                     Repeatable.
"#;

pub(super) const CONFIGURATION_USAGE: &str = r#"usage: wasmplc-build configuration [-h] [--config CONFIG] [--io-map IO_MAP]
                                   [--globals GLOBALS] [--py-name PY_NAME]
"#;

pub(super) const AOT_HELP: &str = r#"usage: wasmplc-build aot [-h] -o OUT
                         [--aot-target {esp32s3,host,rp2040,stm32f7_fpu,stm32f7_vfp}]
                         [--wamrc WAMRC]
                         wasm

positional arguments:
  wasm                  the module to compile

options:
  -h, --help            show this help message and exit
  -o OUT, --out OUT     the .aot to write
  --aot-target {esp32s3,host,rp2040,stm32f7_fpu,stm32f7_vfp}
                        which device the .aot is for (default: this one)
  --wamrc WAMRC         the wamrc to compile with (default: WASMPLC_WAMRC_BIN,
                        else wamrc on PATH)
"#;

pub(super) const AOT_USAGE: &str = r#"usage: wasmplc-build aot [-h] -o OUT
                         [--aot-target {esp32s3,host,rp2040,stm32f7_fpu,stm32f7_vfp}]
                         [--wamrc WAMRC]
                         wasm
"#;

pub(super) const AOT_TARGETS_HELP: &str = r#"usage: wasmplc-build aot-targets [-h]

options:
  -h, --help  show this help message and exit
"#;

pub(super) const AOT_TARGETS_USAGE: &str = r#"usage: wasmplc-build aot-targets [-h]
"#;
