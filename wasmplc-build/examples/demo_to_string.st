(* demo_to_string.st - every kind of *_TO_STRING, each compared with the
   text it is: a number as its decimal literal, a date or time as its
   typed literal (wasmplc-toolchain/modkit/printf/ formats the reals). Each
   answer is a BOOL a test reads. matiec writes a bit string in hex and a
   TOD's fraction to the microsecond (wasmplc-toolchain/wasmplc-build/IECF.md). *)
PROGRAM main
VAR
    ok_int, ok_neg, ok_real, ok_real_frac, ok_lreal, ok_dword : BOOL;
    ok_time, ok_date, ok_tod, ok_tod_frac, ok_dt : BOOL;
    ok_real_big, ok_lreal_digits : BOOL;
    real_text_len : INT;
END_VAR
ok_int := INT_TO_STRING(INT#42) = '42';
ok_neg := DINT_TO_STRING(DINT#-123456) = '-123456';
ok_real := REAL_TO_STRING(REAL#2.5) = '2.5';
(* A REAL prints the 7 significant digits it holds, as on CODESYS -
   not matiec's 10, which read '0.1000000015' and '50.09999847'
   (wasmplc-toolchain/wasmplc-build/matiec_overrides.h, spec/standard-functions.md). *)
ok_real_frac := REAL_TO_STRING(REAL#0.1) = '0.1';
ok_real_big := REAL_TO_STRING(REAL#16777216.0) = '1.677722e+07';
(* An LREAL prints its 15 - matiec's 10 cut this one to '0.123456789'. *)
ok_lreal := LREAL_TO_STRING(LREAL#0.1) = '0.1';
ok_lreal_digits := LREAL_TO_STRING(LREAL#0.123456789012) = '0.123456789012';
ok_dword := DWORD_TO_STRING(DWORD#255) = '255';
ok_time := TIME_TO_STRING(T#1d2h3m4s500ms) = 'T#1d2h3m4s500ms';
ok_date := DATE_TO_STRING(D#2026-10-03) = 'D#2026-10-03';
ok_tod := TOD_TO_STRING(TOD#12:34:56) = 'TOD#12:34:56';
ok_tod_frac := TOD_TO_STRING(TOD#12:34:56.5) = 'TOD#12:34:56.500';
ok_dt := DT_TO_STRING(DT#2026-10-03-12:34:56) = 'DT#2026-10-03-12:34:56';
real_text_len := LEN(REAL_TO_STRING(REAL#0.1));
END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
        PROGRAM instance0 WITH task0 : main;
    END_RESOURCE
END_CONFIGURATION
