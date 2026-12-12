# Ore Hub in one image: orehub (Hub + engine), orec and oredb.
# Build from the repository root:  docker build -f hub/Dockerfile -t ore-hub .
# Run `orehub serve` or `orehub engine` (see hub/compose.yaml).

FROM node:22-bookworm-slim AS ui
RUN corepack enable
WORKDIR /src
COPY web/content/docs web/content/docs
COPY hub/ui/package.json hub/ui/pnpm-lock.yaml hub/ui/
RUN cd hub/ui && pnpm install --frozen-lockfile
COPY hub/ui hub/ui
RUN mkdir -p hub/internal/web && cd hub/ui && pnpm build

FROM golang:1.27-bookworm AS go
WORKDIR /src/hub
COPY hub/go.mod hub/go.sum ./
RUN go mod download
COPY hub .
COPY --from=ui /src/hub/internal/web/dist internal/web/dist
RUN CGO_ENABLED=0 go build -trimpath -ldflags="-s -w" -o /out/orehub ./cmd/orehub

FROM rust:1-bookworm AS rust
WORKDIR /src
COPY Cargo.toml Cargo.lock* ./
COPY src src
COPY std std
COPY runtime runtime
COPY oredb oredb
RUN --mount=type=cache,target=/src/target --mount=type=cache,target=/src/oredb/target --mount=type=cache,target=/usr/local/cargo/registry \
    cargo build --release && (cd oredb && cargo build --release) && \
    mkdir -p /out && cp target/release/orec oredb/target/release/oredb /out/

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends bubblewrap util-linux ca-certificates gcc libc6-dev && rm -rf /var/lib/apt/lists/* \
    && useradd --system --home /var/lib/ore --create-home ore && install -d -o ore -g ore /var/lib/ore/data
# ORE_HOME layout: std/, examples/, target/release/orec, oredb/target/release/oredb
COPY std /opt/ore/std
COPY examples /opt/ore/examples
COPY --from=rust /out/orec /opt/ore/target/release/orec
COPY --from=rust /out/oredb /opt/ore/oredb/target/release/oredb
COPY --from=go /out/orehub /usr/local/bin/orehub
ENV ORE_HOME=/opt/ore HUB_DATA=/var/lib/ore/data
USER ore
WORKDIR /var/lib/ore
CMD ["orehub", "serve"]
