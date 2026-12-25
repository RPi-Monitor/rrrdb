# Test environment image for rrrdb, multi-architecture.
#
# This image contains ONLY the environment (Debian + rrdtool + python3 + Rust):
# the source code is NOT copied (no COPY) — it is volume-mounted at
# docker run time, which avoids rebuilding the image on every code change.
#
# Build (once per arch, or when this Dockerfile changes):
#   docker build --platform linux/amd64  -f tests/docker/Dockerfile -t rrrdb-env:amd64 .
#   docker build --platform linux/arm64  -f tests/docker/Dockerfile -t rrrdb-env:arm64 .
#   docker build --platform linux/arm/v7 -f tests/docker/Dockerfile -t rrrdb-env:armhf .
#
# Run (tests on the current code, volume-mounted):
#   docker run --rm --platform linux/arm64 \
#     -v "$PWD:/rrrdb" -v rrrdb-target-arm64:/rrrdb/target -w /rrrdb \
#     rrrdb-env:arm64
#
# Under linux/arm64 and linux/arm/v7, execution goes through QEMU (binfmt).

FROM debian:bookworm@sha256:1d04200c2ece1d4d75a2a6f8e11ebce7d86a2ae28b34bb2c9cbb3ee9f4953e75

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        rrdtool \
        nodejs \
        python3 \
        ca-certificates \
        curl \
        build-essential \
    && rm -rf /var/lib/apt/lists/*

RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain 1.97.1
ENV PATH=/root/.cargo/bin:$PATH

WORKDIR /rrrdb

# The code is volume-mounted: tests run on the current checkout.
# target/ is a separate volume to avoid polluting the host checkout and to
# keep the build cache between runs.
CMD ["sh", "-c", "cargo fmt --check && cargo clippy --all-targets --all-features -- -D warnings && cargo test"]
