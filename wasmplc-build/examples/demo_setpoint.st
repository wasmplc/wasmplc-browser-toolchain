(* demo_setpoint.st - a setpoint an operator writes (wasmplc-core/spec/abi.md §5c):
 * a plain PROGRAM-local REAL and a VAR RETAIN, neither with an address,
 * written from outside and used by the next scan. `hot` follows the
 * setpoint so a test can see the program act on the written value, not
 * only find it in the region.
 *)
PROGRAM main
VAR
    setpoint : REAL := 20.0;
    hot : BOOL;
END_VAR
VAR RETAIN
    batches : DINT := 7;
END_VAR
VAR
    tmr : TON;
END_VAR
hot := setpoint > 50.0;
tmr(IN := hot, PT := T#1s);
END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
        PROGRAM instance0 WITH task0 : main;
    END_RESOURCE
END_CONFIGURATION
