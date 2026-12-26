# Generates MicroPython's embed-port C sources into micropython_embed/,
# using THIS directory's mpconfigport.h (the qstr tables and generated
# headers depend on the config, so the tree must be generated with the
# production one). One-time setup, like building matiec:
#
#     make -C wasmplc-toolchain/wasmplc-build/mpy MPY_DIR=/path/to/micropython
#
# The checkout is pinned at 06bcfd5 (see wasmplc-toolchain/wasmplc-build/README.md); the
# generated tree is gitignored (3 MB of generated C, reproducible).
MICROPYTHON_TOP = $(MPY_DIR)
include $(MPY_DIR)/ports/embed/embed.mk
