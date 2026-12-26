PROGRAM main
VAR
    start AT %IX0.0 : BOOL;
    halt AT %IX0.1 : BOOL;
    motor AT %QX0.0 : BOOL;
    lamp AT %QX0.2 : BOOL;
    counter AT %QD4 : DINT;
    setpoint AT %MD0 : DINT;
END_VAR

motor := (start OR motor) AND NOT halt;
counter := counter + 1;

END_PROGRAM
