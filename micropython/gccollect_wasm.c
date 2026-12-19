// mpy-cross as a browser checker: one file per fresh instance, then exit.
// A conservative stack scan cannot see pointers held in Wasm locals, so
// this collector never frees: running out of heap is a clean MemoryError.
#include "py/gc.h"
void gc_collect(void) {
}
