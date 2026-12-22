# CI environment image for the rrrdb GitHub Actions jobs.
#
# Built and published to GHCR by .github/workflows/ci-image.yml only when
# this Dockerfile (or the workflow) changes. The source code is not copied:
# each job checks out the repository and runs inside this image.
#
# Image: ghcr.io/xavierberger/rrrdb/ci:latest

FROM ubuntu:24.04@sha256:541f4bc68ba6724c7bbf055e3f8e9fd1be134f690a5521a22e7904249ed82f09

ENV DEBIAN_FRONTEND=noninteractive \
    CARGO_TERM_COLOR=always \
    PATH=/root/.cargo/bin:$PATH

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        build-essential \
        ca-certificates \
        curl \
        gcc-multilib \
        git \
        nodejs \
        python3 \
        rrdtool \
    && rm -rf /var/lib/apt/lists/*

# Toolchains pinned by rust-toolchain.toml and scripts/generate-reports.sh.
RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
        | sh -s -- -y --profile minimal --default-toolchain 1.97.1 \
    && rustup component add rustfmt clippy \
    && rustup toolchain install nightly-2026-10-29 --component llvm-tools-preview \
    && rustup target add i686-unknown-linux-gnu \
    && rustup target add --toolchain nightly-2026-10-29 i686-unknown-linux-gnu

RUN cargo install cargo-llvm-cov --version 0.9.1 --locked \
    && cargo install cargo-mutants --version 27.1.0 --locked

WORKDIR /rrrdb
