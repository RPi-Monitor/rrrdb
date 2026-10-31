# Image d'environnement de test pour rrrdb, multi-architecture.
#
# Cette image ne contient QUE l'environnement (Debian + rrdtool + Rust) :
# le code source n'est PAS copié (pas de COPY) — il est monté en volume au
# moment du docker run, ce qui évite de rebuilder l'image à chaque changement
# de code.
#
# Build (une seule fois par arch, ou si ce Dockerfile change) :
#   docker build --platform linux/amd64  -f tests/docker/Dockerfile -t rrrdb-env:amd64 .
#   docker build --platform linux/arm64  -f tests/docker/Dockerfile -t rrrdb-env:arm64 .
#   docker build --platform linux/arm/v7 -f tests/docker/Dockerfile -t rrrdb-env:armhf .
#
# Run (tests sur le code courant monté en volume) :
#   docker run --rm --platform linux/arm64 \
#     -v "$PWD:/rrrdb" -v rrrdb-target-arm64:/rrrdb/target -w /rrrdb \
#     rrrdb-env:arm64
#
# Sous linux/arm64 et linux/arm/v7, l'exécution passe par QEMU (binfmt).

FROM debian:bookworm

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        rrdtool \
        ca-certificates \
        curl \
        build-essential \
    && rm -rf /var/lib/apt/lists/*

RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain stable
ENV PATH=/root/.cargo/bin:$PATH

WORKDIR /rrrdb

# Le code est monté en volume : les tests tournent sur le dépôt courant.
# target/ est un volume séparé pour ne pas polluer le dépôt hôte et garder
# le cache de compilation entre les runs.
CMD ["sh", "-c", "cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test"]
