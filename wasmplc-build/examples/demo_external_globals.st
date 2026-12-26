(* Spike: can VAR_GLOBAL AT ... in CONFIGURATION + VAR_EXTERNAL in a
   PROGRAM work if matiec_glue.c supplies the __GET/SET_GLOBAL accessors?
   This is the exact shape that failed last session (bug #6 in memory). *)
PROGRAM main
VAR_EXTERNAL
    g_di0 : BOOL;
    g_do0 : BOOL;
    g_ai0 : INT;
END_VAR
VAR
    local_toggle : BOOL;
END_VAR

(* Read a global input, write a global output -- both directions of the
   accessor machinery, plus a 16-bit one so it's not all BOOL. *)
g_do0 := g_di0 OR local_toggle;
local_toggle := NOT local_toggle;

END_PROGRAM

CONFIGURATION Config0
    VAR_GLOBAL
        g_di0 AT %IX0.0 : BOOL;
        g_do0 AT %QX0.0 : BOOL;
        g_ai0 AT %IW1 : INT;
    END_VAR
    RESOURCE Res0 ON PLC
        TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
        PROGRAM instance0 WITH task0 : main;
    END_RESOURCE
END_CONFIGURATION
