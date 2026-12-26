(* demo_fbd.st - a function block diagram through the full pipeline,
 * exactly as the graphical path produces it (spec/graphical-languages.md
 * §3, §8 G1): the POU below is byte-for-byte what the Workbench's FBD
 * generator emits for the motor diagram in
 * workbench/src/lib/graphical/fbd-generate.test.ts ("demo diagram parity"
 * test guards the match - edit either side and that test fails), and the
 * CONFIGURATION mirrors what the server generates from wasmplc.json.
 *
 * matiec has NO FBD front-end, so unlike demo_sfc.st this file is not a
 * language matiec parses - it is the OUTPUT of our own graph->ST
 * generator, which is the entire point of the test: the diagram compiles
 * because it stopped being a diagram before matiec ever saw it.
 *
 * The circuit is a seal-in latch feeding a warm-up timer:
 *   run  := (start OR run) AND NOT halt      - the latch, feedback via
 *                                              the VARIABLE, as in FBD
 *   warmup(IN := run, PT := T#2s)            - a block with state
 *   warm := warmup.Q                         - reads it back
 * Note every operator is emitted as a CALL - AND(...), OR(...) - which is
 * legal ST and is what lets the generator avoid building expressions by
 * concatenation (and so avoid operator precedence entirely).
 *)
PROGRAM Motor
VAR
    start AT %IX0.0 : BOOL;
    halt AT %IX0.1 : BOOL;
    run AT %QX0.0 : BOOL;
    warm AT %QX0.1 : BOOL;
END_VAR
VAR
    warmup : TON;
END_VAR

run := AND(OR(start, run), NOT(halt));
warmup(IN := run, PT := T#2s);
warm := warmup.Q;

END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
        PROGRAM instance0 WITH task0 : Motor;
    END_RESOURCE
END_CONFIGURATION
