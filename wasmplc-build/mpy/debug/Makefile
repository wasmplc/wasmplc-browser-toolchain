# Generates the DEBUG embed tree (settrace VM hooks compiled in) into
# THIS directory's micropython_embed/, using debug/mpconfigport.h. The
# generated headers (qstr tables above all) depend on the config, so the
# debug config gets its own tree - never mix it with ../micropython_embed.
#
#     make -C wasmplc-toolchain/wasmplc-build/mpy/debug MPY_DIR=/path/to/micropython
#
# Same pinned checkout as the production tree (wasmplc-toolchain/wasmplc-build/README.md).
MICROPYTHON_TOP = $(MPY_DIR)
include $(MPY_DIR)/ports/embed/embed.mk
