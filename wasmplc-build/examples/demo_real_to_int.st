(* demo_real_to_int.st - REAL_TO_INT, which does not link without a shim.
 *
 * matiec DECLARES iec_lib_fmod (lib/C/iec_std_lib.h:69) and ships no
 * definition, expecting the runtime to supply libm's. Freestanding wasm32
 * has no libm, so before matiec_glue.c defined one this program failed at
 * LINK with "undefined symbol: iec_lib_fmod" - naming something no user
 * wrote, in a program doing nothing exotic.
 *
 * The values are not arbitrary. IEC 61131-3 rounds REAL_TO_INT half to
 * EVEN (matiec's __real_round), so 2.5 and 3.5 both land on an even
 * number and in OPPOSITE directions - which is the behaviour a shim that
 * merely truncates, or one that rounds half away from zero, gets wrong.
 * Whether the arithmetic is right is therefore visible in the outputs.
 *)
PROGRAM RealToInt
VAR
    r_2_4 AT %QW0 : INT;   (* 2.4 -> 2, ordinary rounding down *)
    r_2_6 AT %QW2 : INT;   (* 2.6 -> 3, ordinary rounding up *)
    r_2_5 AT %QW4 : INT;   (* 2.5 -> 2, half to EVEN (not 3) *)
    r_3_5 AT %QW6 : INT;   (* 3.5 -> 4, half to EVEN *)
    r_neg AT %QW8 : INT;   (* -2.5 -> -2, half to even, sign preserved *)
    r_big AT %QW10 : INT;  (* a scaled analog value, the real-world case *)
END_VAR
VAR
    raw : REAL := 512.0;
END_VAR

r_2_4 := REAL_TO_INT(2.4);
r_2_6 := REAL_TO_INT(2.6);
r_2_5 := REAL_TO_INT(2.5);
r_3_5 := REAL_TO_INT(3.5);
r_neg := REAL_TO_INT(-2.5);

(* 0..1023 counts scaled to 0..10000, the reason a PLC converts a REAL to
 * an integer at all: 512 * 10000 / 1023 = 5004.88... -> 5005. *)
r_big := REAL_TO_INT(raw * 10000.0 / 1023.0);

END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
        PROGRAM instance0 WITH task0 : RealToInt;
    END_RESOURCE
END_CONFIGURATION
