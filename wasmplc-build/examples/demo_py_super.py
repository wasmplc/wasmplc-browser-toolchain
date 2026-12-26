# A WasmPLC Python soft task (spec/languages.md section 4). Scheduled by
# the task whose instance pou names this file (demo_py.wasmplc.json);
# `io` is predefined - the same located tags ST references, read and
# written on the packed process image. The runtime calls scan() once per
# task interval.
#
# RETAIN declares retained keys (a literal dict - the layout is decided
# at build time): each survives an online program change by path+type
# migration exactly like an ST VAR RETAIN, and arrives at its declared
# cold default on a cold start or when newly added.
#
# The mixed spellings below (io.setpoint / io.SETPOINT's symbol,
# retain.Total / declared "total") are DELIBERATE: io./retain. names
# are IEC identifiers and bind case-insensitively - the pipeline test's
# exact arithmetic proves it against a real scan engine.

RETAIN = {"total": ("DINT", 5)}


def scan():
    retain.Total = retain.total + 1
    io.setpoint = io.COUNTER * 2
    io.LAMP = not io.lamp
