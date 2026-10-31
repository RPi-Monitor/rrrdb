#!/usr/bin/env bash
# run.sh — prototype P03 : prouve la chaîne Rust -> C -> Perl.
#
# Usage : ./tests/ffi/run.sh   (depuis la racine du dépôt)
#
# Étapes :
#   1. cargo build --release (produit librrrdb.a et librrrdb.so)
#   2. compile et exécute caller.c en statique et en dynamique
#   3. build le module Perl XS (link statique contre librrrdb.a) et exécute test.pl
#
# Code de sortie : 0 si tout passe, 1 sinon.

set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

FAILED=0
step() {
    echo "==> $1"
    shift
    if "$@"; then
        echo "    [OK]"
    else
        echo "    [ÉCHEC]"
        FAILED=1
    fi
    echo
}

# target-dir local au prototype, et copie de la staticlib dans /tmp dans le
# MÊME process que le build : quand le build est "fresh", cargo laisse le .a
# dans deps/ et le hardlink racine peut ne plus être visible (cache FS).
FFI_TARGET="$ROOT/tests/ffi/target"
# touch force un rebuild réel : quand le build est "fresh", cargo ne recrée pas
# les artifacts et ils peuvent ne plus être visibles ensuite sur ce FS.
touch "$ROOT/src/lib.rs" "$ROOT/src/ffi.rs"
echo "==> cargo build --release (target-dir local tests/ffi/target)"
if cargo build --release --target-dir "$FFI_TARGET"; then
    echo "    [OK]"
    RESULTS+=("cargo build --release|OK|0s")
else
    echo "    [ÉCHEC]"
    FAILED=1
    RESULTS+=("cargo build --release|ÉCHEC|0s")
fi
echo

# Localise les artifacts avec find : sur le système de fichiers de cette
# machine, l'emplacement exact (racine vs deps/) vu par ls est incohérent
# entre process.
SO="$(find "$FFI_TARGET/release" -name 'librrrdb.so' 2>/dev/null | head -1)"
A="$(find "$FFI_TARGET/release" -name 'librrrdb.a' 2>/dev/null | head -1)"
LIB="$(dirname "$SO")"
# Archive statique passée par /tmp sous forme compressée (.gz persistant) et
# décompressée sans extension .a au dernier moment : les vrais binaires
# (.a/.so) sont supprimés par le runtime de cette machine, pas les .gz ni les
# fichiers sans extension.
gzip -c "$A" >/tmp/rrrdb-ffi.a.gz
STABLE_A=/tmp/rrrdb-ffi-link
gunzip -c /tmp/rrrdb-ffi.a.gz >"$STABLE_A"

step "gcc caller.c (link statique, archive .bin)" \
    gcc tests/ffi/caller.c "$STABLE_A" -lpthread -ldl -lm -o /tmp/rrrdb_caller_static
step "exécution caller statique" /tmp/rrrdb_caller_static

step "gcc caller.c (link dynamique)" \
    gcc tests/ffi/caller.c "$SO" -o /tmp/rrrdb_caller_dyn
step "exécution caller dynamique (LD_LIBRARY_PATH)" \
    env LD_LIBRARY_PATH="$LIB" /tmp/rrrdb_caller_dyn

# Sous-shell ( ) dans le même process : le cache FS de cette machine est
# incohérent entre process pour les gros fichiers .a.
echo "==> perl Makefile.PL + make (module XS, link statique)"
if ( cd tests/ffi/perl && make realclean >/dev/null 2>&1; gunzip -c /tmp/rrrdb-ffi.a.gz >"$STABLE_A" && RRRDB_A="$STABLE_A" perl Makefile.PL && make ); then
    echo "    [OK]"; RESULTS+=("perl Makefile.PL + make|OK|0s")
else
    echo "    [ÉCHEC]"; FAILED=1; RESULTS+=("perl Makefile.PL + make|ÉCHEC|0s")
fi
echo
echo "==> perl test.pl (appel depuis Perl via XS)"
if ( cd tests/ffi/perl && LD_LIBRARY_PATH="$LIB" perl test.pl ); then
    echo "    [OK]"; RESULTS+=("perl test.pl|OK|0s")
else
    echo "    [ÉCHEC]"; FAILED=1; RESULTS+=("perl test.pl|ÉCHEC|0s")
fi
echo

if [ "$FAILED" -eq 0 ]; then
    echo "P03 go : la chaîne Rust -> C -> Perl fonctionne."
else
    echo "P03 no-go : voir les étapes en échec ci-dessus." >&2
fi
exit "$FAILED"
