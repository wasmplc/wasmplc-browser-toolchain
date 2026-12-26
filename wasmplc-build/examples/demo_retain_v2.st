(* demo_retain_v2.st - retain-migration test, layout "v2" (wasmplc-core/spec/abi.md §5).
 * See demo_retain_v1.st. scan_counter must be carried by path+type even
 * though its retain-region offset shifts (`lead` now precedes it); `lead`
 * and `added` are new and must land on their IEC cold defaults (99, 42),
 * NOT zero and NOT bytes carried from v1's dropped `keep`.
 *)
PROGRAM main
VAR
    sp AT %IW0 : INT;
    echo AT %QW0 : INT;
END_VAR
VAR RETAIN
    lead : INT := 99;       (* new, precedes scan_counter -> shifts its offset *)
    scan_counter : DINT;    (* carried from v1 *)
    added : INT := 42;      (* new, cold default *)
END_VAR

scan_counter := scan_counter + 1;
echo := sp;

END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
        PROGRAM instance0 WITH task0 : main;
    END_RESOURCE
END_CONFIGURATION
