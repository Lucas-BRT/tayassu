FROM rust:1.99.1-slim-bookworm AS builder
WORKDIR /app
COPY Cargo.toml Cargo.lock install.sh ./
COPY apps ./apps
COPY crates ./crates
COPY tools ./tools
RUN cargo build --release --locked -p toly-mirror

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=builder /app/target/release/toly-mirror /usr/local/bin/toly-mirror
ENV TOLY_MIRROR_BIND=0.0.0.0:3000
ENV TOLY_MIRROR_DATA=/data/releases
VOLUME ["/data"]
EXPOSE 3000
CMD ["toly-mirror"]
