#!/usr/bin/env bash
# run-tests.sh — lance tous les tests de rrrdb et affiche le rapport sur stdout.
#
# Usage :
#   ./run-tests.sh                 # tests locaux + tests Docker multi-arch (amd64, arm64, arm/v7)
#   ./run-tests.sh --skip-docker   # tests locaux uniquement (rapide)
#   ./run-tests.sh --help
#
# Le rapport est affiché sur stdout uniquement : aucun fichier .md n'est
# enregistré dans reports/.
#
# Cache Docker : les images d'environnement rrrdb-env:{amd64,arm64,armhf}
# ne sont rebuildées que si le Dockerfile change (hash dans
# reports/.docker-env-hash, fichier caché non versionné). Le code source est
# monté en volume au moment du docker run : aucun rebuild quand le code change.
#
# Code de sortie : 0 si toutes les étapes passent, 1 sinon.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

SKIP_DOCKER=0
for arg in "$@"; do
    case "$arg" in
        --skip-docker) SKIP_DOCKER=1 ;;
        --help|-h)
            sed -n '2,15p' "${BASH_SOURCE[0]}"
            exit 0
            ;;
        *)
            echo "Option inconnue : $arg (voir --help)" >&2
            exit 2
            ;;
    esac
done

REPORT_DIR="reports"
mkdir -p "$REPORT_DIR"
HASH_FILE="$REPORT_DIR/.docker-env-hash"
# Plateforme Docker -> tag d'image d'environnement local (images séparées :
# plus robuste que le manifest multi-arch avec podman/buildah).
PLATFORMS="linux/amd64:amd64 linux/arm64:arm64 linux/arm/v7:armhf"

FAILED=0
declare -a RESULTS=()

# Exécute une étape et affiche son résultat. Le détail de la commande est
# affiché en flux ; le statut est mémorisé pour le récapitulatif final.
# run_step <titre> <commande...>
run_step() {
    local title="$1"
    shift
    local start end duration status
    start=$(date +%s)
    echo "==> $title"
    if "$@"; then
        status="OK"
    else
        status="ÉCHEC"
        FAILED=1
    fi
    end=$(date +%s)
    duration=$((end - start))
    RESULTS+=("$title|$status|${duration}s")
    echo "    [$status] (${duration}s)"
    echo
}

# Hash du Dockerfile : invalide le cache des images d'environnement.
env_hash() {
    sha256sum tests/docker/Dockerfile | cut -d' ' -f1
}

echo "# Rapport de tests rrrdb"
echo
echo "- Date : $(date '+%Y-%m-%d %H:%M:%S %z')"
echo "- Hôte : $(uname -sm)"
echo "- Rust : $(cargo --version 2>/dev/null || echo 'cargo introuvable')"
echo "- rrdtool (oracle) : $(rrdtool --version 2>/dev/null | head -1; true)"
echo
echo "## Détail des étapes"
echo

run_step "cargo fmt --check" cargo fmt --check
run_step "cargo clippy --all-targets -- -D warnings" cargo clippy --all-targets -- -D warnings
run_step "cargo test (local)" cargo test

if [ "$SKIP_DOCKER" -eq 0 ] && command -v docker >/dev/null 2>&1; then
    HASH="$(env_hash)"
    CACHED=1
    for pt in $PLATFORMS; do
        docker image inspect "rrrdb-env:${pt#*:}" >/dev/null 2>&1 || CACHED=0
    done
    if [ "$CACHED" -eq 1 ] && [ -f "$HASH_FILE" ] && [ "$(cat "$HASH_FILE")" = "$HASH" ]; then
        CACHED=1
    else
        CACHED=0
    fi
    if [ "$CACHED" -eq 0 ]; then
        # Build des images d'environnement (une seule fois par arch tant que
        # le Dockerfile ne change pas).
        for pt in $PLATFORMS; do
            p="${pt%%:*}"; tag="rrrdb-env:${pt#*:}"
            run_step "docker build env $p -> $tag" \
                docker build --platform "$p" -f tests/docker/Dockerfile -t "$tag" .
        done
        if [ "$FAILED" -eq 0 ]; then
            echo "$HASH" >"$HASH_FILE"
        fi
    fi
    # Tests sur le code courant, monté en volume dans l'image d'environnement.
    # target/ est un volume nommé séparé : pas de pollution du dépôt hôte et
    # cache de compilation conservé entre les runs.
    for pt in $PLATFORMS; do
        p="${pt%%:*}"; tag="${pt#*:}"
        run_step "docker run tests $p (volume $SCRIPT_DIR, image rrrdb-env:$tag)" \
            docker run --rm --platform "$p" \
            -v "$SCRIPT_DIR:/rrrdb" -v "rrrdb-target-$tag:/rrrdb/target" -w /rrrdb \
            "rrrdb-env:$tag"
    done
elif [ "$SKIP_DOCKER" -eq 0 ]; then
    echo "==> docker absent : étape multi-arch ignorée"
    RESULTS+=("docker multi-arch|IGNORÉ (docker absent)|-")
fi

echo "## Récapitulatif"
echo
echo "| Étape | Résultat | Durée |"
echo "|---|---|---|"
for r in "${RESULTS[@]}"; do
    IFS='|' read -r title status duration <<<"$r"
    echo "| $title | $status | $duration |"
done
echo
if [ "$FAILED" -eq 0 ]; then
    echo "**Résultat global : OK**"
else
    echo "**Résultat global : ÉCHEC**"
fi

exit "$FAILED"
