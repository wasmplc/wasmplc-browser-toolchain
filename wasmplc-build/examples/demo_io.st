(* demo_io.st - I/O-mapped project fixture (ARCHITECTURE.md §7).
   The I/O topology lives in the sibling demo_io_map.json, the single
   source of truth the Workbench's device tree edits; at build time
   (wasmplc-build st --io-map demo_io_map.json) the toolchain generates the
   channels' VAR_GLOBAL AT declarations and splices them into this
   CONFIGURATION - they are never written into project text by hand.
   Programs reach the channels the IEC-orthodox way: VAR_EXTERNAL. *)
PROGRAM main
VAR_EXTERNAL
    pcf8574_20_pin3 : BOOL;
    pcf8574_20_pin4 : BOOL;
    gpio0_5 : BOOL;
END_VAR
VAR
    cycle_count : INT;
END_VAR

(* Trivial but real logic touching every channel: mirror the expander's
   input pin onto its output pin unless the GPIO line overrides it. *)
pcf8574_20_pin4 := pcf8574_20_pin3 OR gpio0_5;
cycle_count := cycle_count + 1;

END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
        PROGRAM instance0 WITH task0 : main;
    END_RESOURCE
END_CONFIGURATION
