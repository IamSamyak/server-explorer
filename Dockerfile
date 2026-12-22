FROM rust:1.90-bookworm AS builder
WORKDIR /build
COPY Cargo.toml ./
COPY src ./src
COPY web ./web
RUN cargo build --release

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends libgcc-s1 && rm -rf /var/lib/apt/lists/*
RUN useradd --system --uid 10001 --no-create-home explorer
COPY --from=builder /build/target/release/server-explorer /usr/local/bin/server-explorer
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/server-explorer"]
