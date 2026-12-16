FROM rust:1.94-bookworm AS builder
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
# Create dummy src for dependency caching
RUN mkdir src && echo 'fn main() {}' > src/main.rs
RUN cargo build --release 2>/dev/null || true
# Copy real source and build
COPY src/ src/
COPY migrations/ migrations/
RUN touch src/main.rs && cargo build --release

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --shell /usr/sbin/nologin dockpanel \
    && mkdir -p /var/lib/dockpanel/thumbnails && chown -R dockpanel:dockpanel /var/lib/dockpanel
COPY --from=builder /app/target/release/dockpanel-api /usr/local/bin/
USER dockpanel
EXPOSE 3000
ENTRYPOINT ["dockpanel-api"]
