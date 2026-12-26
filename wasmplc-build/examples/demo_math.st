(* demo_math.st - every math function matiec's standard library has,
   once each, into LREALs a test reads back (wasmplc-toolchain/modkit/libm/, the
   iec_lib_* wrappers in matiec_glue.c). *)
PROGRAM main
VAR
    r_sqrt, r_sin, r_cos, r_tan, r_asin, r_acos, r_atan : LREAL;
    r_exp, r_ln, r_log, r_expt, r_str : LREAL;
    r_real : REAL;
    i_half_even, i_half_up : INT;
END_VAR
r_sqrt := SQRT(LREAL#2.0);
r_sin := SIN(LREAL#1.0);
r_cos := COS(LREAL#1.0);
r_tan := TAN(LREAL#1.0);
r_asin := ASIN(LREAL#0.5);
r_acos := ACOS(LREAL#0.5);
r_atan := ATAN(LREAL#1.0);
r_exp := EXP(LREAL#1.0);
r_ln := LN(LREAL#10.0);
r_log := LOG(LREAL#1000.0);
r_expt := EXPT(LREAL#2.0, LREAL#10.0);
r_str := STRING_TO_LREAL('2.5');
r_real := SQRT(REAL#2.0);
i_half_even := REAL_TO_INT(REAL#2.5);
i_half_up := REAL_TO_INT(REAL#3.5);
END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
        PROGRAM instance0 WITH task0 : main;
    END_RESOURCE
END_CONFIGURATION
