(* demo_globals.st - uses demo_globals.gvl's globals by name, with no
   VAR_EXTERNAL of its own: the build injects them. A FUNCTION_BLOCK
   reaches a global the same way a PROGRAM does. *)
FUNCTION_BLOCK Accumulate
VAR_INPUT
    amount : DINT;
END_VAR
total := total + amount;
END_FUNCTION_BLOCK

PROGRAM main
VAR
    acc : Accumulate;
END_VAR
counter := counter + increment;
IF counter > top_value THEN
    counter := 0;
END_IF;
acc(amount := 1);
END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
        PROGRAM instance0 WITH task0 : main;
    END_RESOURCE
END_CONFIGURATION
