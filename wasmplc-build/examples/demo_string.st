(* demo_string.st - plain STRING variables in a program, watchable as
   matiec stores them: a length byte and 126 characters (wasmplc-core/spec/abi.md §6). *)
PROGRAM main
VAR
    greeting : STRING := 'hello';
    message : STRING;
    msg_len : INT;
    same : BOOL;
    before : BOOL;
END_VAR
message := CONCAT(greeting, ' world');
msg_len := LEN(message);
same := message = 'hello world';
before := 'apple' < greeting;
END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
        PROGRAM instance0 WITH task0 : main;
    END_RESOURCE
END_CONFIGURATION
