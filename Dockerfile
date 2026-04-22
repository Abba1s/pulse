# ===============================
# Stage 1: Build backend
# ===============================
FROM rust:1.87-slim-bookworm AS backend-builder

WORKDIR /build

# Install native deps
RUN apt-get update && apt-get install -y \
    pkg-config \
    libssl-dev \
    libpq-dev \
    && rm -rf /var/lib/apt/lists/*

# Copy workspace files
COPY Cargo.toml Cargo.lock ./
COPY shared ./shared
COPY backend ./backend
COPY frontend ./frontend

# Build backend
WORKDIR /build/backend
RUN cargo build --release -p pulse-backend


# ===============================
# Stage 2: Build frontend
# ===============================
FROM rust:1.87-slim-bookworm AS frontend-builder

WORKDIR /build

# Install wasm target + tools
RUN rustup target add wasm32-unknown-unknown
RUN cargo install wasm-pack wasm-bindgen-cli

# Install Node.js 20
RUN apt-get update && apt-get install -y curl \
    && curl -fsSL https://deb.nodesource.com/setup_20.x | bash - \
    && apt-get install -y nodejs \
    && rm -rf /var/lib/apt/lists/*

# Copy workspace
COPY Cargo.toml Cargo.lock ./
COPY shared ./shared
COPY frontend ./frontend

# Build WASM binary
RUN cargo build --release -p frontend --target wasm32-unknown-unknown

# Generate JS bindings
WORKDIR /build/frontend
RUN wasm-pack build --target web --out-dir pkg --no-typescript


# ===============================
# Stage 3: Runtime image
# ===============================
FROM debian:bookworm-slim AS runtime

WORKDIR /app

# Runtime deps
RUN apt-get update && apt-get install -y \
    libssl3 \
    libpq5 \
    ca-certificates \
    curl \
    && rm -rf /var/lib/apt/lists/*

# Backend binary
COPY --from=backend-builder /build/backend/target/release/pulse-backend /app/pulse-backend

# Frontend static assets
COPY --from=frontend-builder /build/frontend/pkg /app/static/pkg
COPY --from=frontend-builder /build/frontend/index.html /app/static/
COPY --from=frontend-builder /build/frontend/styles.css /app/static/

# Environment
ENV RUST_LOG=info
ENV DATABASE_URL=postgres://postgres:postgres@localhost:5432/postgres
ENV STATIC_DIR=/app/static

EXPOSE 8080

HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
    CMD curl -f http://localhost:8080/health || exit 1

CMD ["/app/pulse-backend"]