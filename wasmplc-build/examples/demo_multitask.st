PROGRAM fast_prog
VAR
    counter_fast AT %QD0 : DINT;  (* bytes 0-3 of Q space *)
END_VAR
counter_fast := counter_fast + 1;
END_PROGRAM

PROGRAM slow_prog
VAR
    counter_slow AT %QD4 : DINT;  (* bytes 4-7 - %QD1 would OVERLAP %QD0's
                                     bytes 1-3 now that addresses are the
                                     packed-image layout (wasmplc-1); the
                                     old declaration-order layout silently
                                     ignored the collision *)
END_VAR
counter_slow := counter_slow + 1;
END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK fast_task(INTERVAL := T#10ms, PRIORITY := 0);
        TASK slow_task(INTERVAL := T#50ms, PRIORITY := 1);
        PROGRAM fast_inst WITH fast_task : fast_prog;
        PROGRAM slow_inst WITH slow_task : slow_prog;
    END_RESOURCE
END_CONFIGURATION
