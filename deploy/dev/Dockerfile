# Imagem de DESENVOLVIMENTO e CI: Rust + GStreamer 1.24 (Ubuntu 24.04).
# Não é a forma de implantação em produção (ver ARCHITECTURE.md §8).
FROM ubuntu:24.04

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
        build-essential ca-certificates curl git pkg-config \
        libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
        gstreamer1.0-plugins-base gstreamer1.0-plugins-good \
        gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly \
        gstreamer1.0-libav gstreamer1.0-tools \
        libsqlite3-dev libssl-dev \
    && rm -rf /var/lib/apt/lists/*

ARG RUST_VERSION=stable
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal \
        --default-toolchain ${RUST_VERSION} --component rustfmt,clippy
ENV PATH=/root/.cargo/bin:${PATH}

WORKDIR /workspace
