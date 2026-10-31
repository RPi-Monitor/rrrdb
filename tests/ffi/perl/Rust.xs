#include <stdint.h>
#include "EXTERN.h"
#include "perl.h"
#include "XSUB.h"

/* Fonction exposée par le crate Rust via l'ABI C (src/ffi.rs). */
extern uint32_t rrrdb_abi_version(void);

MODULE = RPiMonitor::RRD::Rust    PACKAGE = RPiMonitor::RRD::Rust

U32
abi_version(...)
    CODE:
        RETVAL = rrrdb_abi_version();
    OUTPUT:
        RETVAL
