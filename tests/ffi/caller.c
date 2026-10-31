/* caller.c — prototype P03 : appelle la fonction Rust via l'ABI C.
 *
 * Compile statique :  gcc caller.c target/release/librrrdb.a -lpthread -ldl -lm -o caller_static
 * Compile dynamique : gcc caller.c -Ltarget/release -lrrrdb -o caller_dyn
 *                    LD_LIBRARY_PATH=target/release ./caller_dyn
 */
#include <stdint.h>
#include <stdio.h>

extern uint32_t rrrdb_abi_version(void);

int main(void) {
    uint32_t v = rrrdb_abi_version();
    printf("rrrdb_abi_version() = %u\n", v);
    return v == 1 ? 0 : 1;
}
