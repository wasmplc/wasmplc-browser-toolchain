(* demo_retain_v1.st - retain-migration test, layout "v1" (wasmplc-core/spec/abi.md §5).
 * Paired with demo_retain_v2.st for test_retain_migration_changed_layout:
 * v2 carries scan_counter, inserts `lead` before it (shifting its
 * retain-region offset), adds `added`, and drops `keep`. Two genuinely
 * different retain layouts - a raw byte copy across the online change
 * would land the wrong bytes; only path+type migration is correct.
 *)
PROGRAM main
VAR
    sp AT %IW0 : INT;
    echo AT %QW0 : INT;
END_VAR
VAR RETAIN
    scan_counter : DINT;    (* must be carried across the online change *)
    keep : INT := 7;        (* dropped in v2 *)
END_VAR

scan_counter := scan_counter + 1;
keep := keep + 1;
echo := sp;

END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
        PROGRAM instance0 WITH task0 : main;
    END_RESOURCE
END_CONFIGURATION
