# Pulse - PostgreSQL Real-Time Visualizer

A high-performance, real-time monitoring dashboard for PostgreSQL built with **Rust**, **Dioxus**, **Axum**, and **SQLx**.

![Architecture](https://img.shields.io/badge/stack-Rust%20%7C%20Dioxus%20%7C%20Axum%20%7C%20SQLx-orange)
![License](https://img.shields.io/badge/license-MIT-blue)

## Architecture Overview

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                              PULSE ARCHITECTURE                             │
├─────────────────────────────────────────────────────────────────────────────┤
│                                                                             │
│  ┌─────────────────┐     WebSocket      ┌─────────────────────────────────┐ │
│  │   Dioxus Web    │◄──────────────────►│         Axum Backend            │ │
│  │    Frontend     │   Real-time Stream │                                 │ │
│  │                 │                    │  ┌───────────────────────────┐  │ │
│  │ • WAL Heartbeat │                    │  │   Metric Collectors       │  │ │
│  │ • Bloat Heatmap │                    │  │                           │  │ │
│  │ • Query Stream  │                    │  │  ┌─────────────────────┐  │  │ │
│  │                 │                    │  │  │ WAL Collector       │  │  │ │
│  │ SVG Charts      │                    │  │  │ (500ms interval)    │  │  │ │
│  │ CSS Animations  │                    │  │  └─────────────────────┘  │  │ │
│  │ WebSocket API   │                    │  │                           │  │ │
│  │                 │                    │  │  ┌─────────────────────┐  │  │ │
│  └─────────────────┘                    │  │  │ Bloat Collector     │  │  │ │
│                                         │  │  │ (10s interval)      │  │  │ │
│                                         │  │  └─────────────────────┘  │  │ │
│                                         │  │                           │  │ │
│                                         │  │  ┌─────────────────────┐  │  │ │
│                                         │  │  │ Query Collector     │  │  │ │
│                                         │  │  │ (500ms interval)    │  │  │ │
│                                         │  │  └─────────────────────┘  │  │ │
│                                         │  └───────────────────────────┘  │ │
│                                         │              │                  | │
│                                         │              ▼                  | │ 
│                                         │  ┌───────────────────────────┐  │ │
│                                         │  │      SQLx + PostgreSQL    │  │ │
│                                         │  │                           │  │ │
│                                         │  │  • pg_stat_activity       │  │ │
│                                         │  │  • pg_stat_user_tables    │  │ │
│                                         │  │  • pg_current_wal_lsn()   │  │ │
│                                         │  │  • pg_stat_database       │  │ │
│                                         │  └───────────────────────────┘  │ │
│                                         └─────────────────────────────────┘ │
│                                                                             │
└─────────────────────────────────────────────────────────────────────────────┘
```

## Features

### 1. WAL Heartbeat Monitor
- **Real-time visualization** of Write-Ahead Log throughput
- **Rhythmic pulse effect** that intensifies with transaction volume
- **60-second rolling history** with smooth SVG animations
- **Checkpoint ripple alerts** when checkpoints occur
- **Dual metrics**: bytes/second and transactions/second

### 2. Table Bloat Heatmap
- **Bird's-eye view** of database health
- **Color-coded severity**: Healthy (green) → Critical (red)
- **Vibration effects** on high-bloat tables
- **Click-to-inspect** detail panel with full metrics
- **Live updates** every 10 seconds

### 3. Query Stream
- **Terminal aesthetic** with syntax highlighting
- **Color-coded execution phases**:
  - 🟢 Green: Fast queries (< 3s)
  - 🟡 Yellow: Slow queries (3-10s)
  - 🟠 Orange: Long-running (10-30s)
  - 🔴 Red: Critical (> 30s or blocked)
- **Auto-scrolling** with smooth animations
- **Real-time duration counters**

## Tech Stack

| Layer | Technology | Purpose |
|-------|------------|---------|
| **Frontend** | Dioxus 0.5 | Reactive UI framework (Rust) |
| **Styling** | Inline CSS + Stylesheets | Cyberpunk terminal aesthetic |
| **Charts** | Custom SVG | Full control over animations |
| **Backend** | Axum 0.7 | High-performance HTTP/WebSocket server |
| **Database** | SQLx 0.7 | Type-safe PostgreSQL queries |
| **Protocol** | WebSocket | Real-time bidirectional communication |

## Quick Start

### Prerequisites
- [Rust](https://rustup.rs/) 1.75+
- [PostgreSQL](https://www.postgresql.org/) 14+ (or use Docker)
- [wasm-pack](https://rustwasm.github.io/wasm-pack/installer/) (for frontend build)

### Option 1: Docker Compose (Recommended)

```bash
# Clone the repository
git clone <repository-url>
cd pulse

# Start with Docker Compose (includes PostgreSQL)
docker-compose up --build

# Or connect to existing PostgreSQL
docker-compose up --build pulse
```

Access the dashboard at: http://localhost:8080

### Option 2: Manual Build

#### 1. Build the Shared Types
```bash
cd shared
cargo build --release
cd ..
```

#### 2. Build and Run Backend
```bash
cd backend

# Set database URL
export DATABASE_URL="postgres://user:password@localhost:5432/dbname"

# Run in development
cargo run

# Or build release
cargo build --release
./target/release/pulse-backend
```

#### 3. Build Frontend
```bash
cd frontend

# Install wasm32 target
rustup target add wasm32-unknown-unknown

# Build with wasm-pack
wasm-pack build --target web --out-dir pkg --no-typescript

# Serve static files (backend serves them automatically)
# Or use a static file server for development:
# python3 -m http.server 3000
```

## Configuration

### Environment Variables

| Variable | Default | Description |
|----------|---------|-------------|
| `DATABASE_URL` | Required | PostgreSQL connection string |
| `RUST_LOG` | `info` | Logging level (error/warn/info/debug/trace) |
| `RUST_BACKTRACE` | `0` | Enable backtraces (1/full) |

### PostgreSQL Permissions

The monitoring user needs these permissions:

```sql
-- For pg_stat_activity
GRANT pg_read_all_stats TO monitoring_user;

-- For pg_stat_user_tables
GRANT SELECT ON pg_stat_user_tables TO monitoring_user;

-- For WAL functions (superuser or specific grants)
-- Note: pg_current_wal_lsn() requires superuser or replication role
ALTER USER monitoring_user WITH SUPERUSER;
-- OR
ALTER USER monitoring_user WITH REPLICATION;
```

## Project Structure

```
pulse/
├── Cargo.toml              # Workspace definition
├── Dockerfile              # Multi-stage build
├── docker-compose.yml      # Full stack deployment
├── README.md               # This file
│
├── shared/                 # Shared types (backend + frontend)
│   ├── Cargo.toml
│   └── src/
│       └── lib.rs          # WsMessage, WalMetrics, etc.
│
├── backend/                # Axum server
│   ├── Cargo.toml
│   └── src/
│       └── main.rs         # WebSocket, collectors, routes
│
└── frontend/               # Dioxus web app
    ├── Cargo.toml
    ├── index.html          # Entry point
    ├── styles.css          # Global styles
    └── src/
        ├── main.rs         # App root, WebSocket client
        └── components/
            ├── mod.rs
            ├── wal_heartbeat.rs    # SVG line chart
            ├── table_bloat.rs      # Heatmap grid
            └── query_stream.rs     # Terminal list
```

## WebSocket Protocol

Messages are JSON with a `type` discriminator:

```json
// Server → Client: WAL metrics
{
  "type": "WalMetrics",
  "payload": {
    "timestamp": "2024-01-15T10:30:00Z",
    "current_lsn": "0/12345678",
    "bytes_per_second": 1048576,
    "xact_per_second": 150.5,
    "checkpoint_in_progress": false,
    "history": [...]
  }
}

// Server → Client: Table bloat data
{
  "type": "TableBloat",
  "payload": [
    {
      "schema": "public",
      "table_name": "users",
      "live_tuples": 1000000,
      "dead_tuples": 50000,
      "bloat_ratio": 0.05,
      "size_pretty": "142 MB"
    }
  ]
}

// Server → Client: Active queries
{
  "type": "QueryStream",
  "payload": [
    {
      "pid": 12345,
      "usename": "app_user",
      "state": "Active",
      "query": "SELECT * FROM large_table...",
      "query_start": "2024-01-15T10:29:50Z"
    }
  ]
}
```

## Performance Characteristics

| Metric | Target | Implementation |
|--------|--------|----------------|
| WAL Updates | 500ms | Background tokio task |
| Query Stream | 500ms | Polling pg_stat_activity |
| Bloat Heatmap | 10s | Cached with incremental updates |
| WebSocket Latency | < 50ms | Broadcast channel |
| Frontend FPS | 60fps | Efficient Dioxus re-renders |
| Memory Usage | < 100MB | Bounded history buffers |

## Security Considerations

1. **Database Credentials**: Use environment variables, never commit secrets
2. **Network**: Run behind reverse proxy (nginx/traefik) for TLS
3. **Permissions**: Grant minimum required PostgreSQL permissions
4. **CORS**: Configured for development; restrict in production

## Development

### Running Tests
```bash
# Backend tests
cd backend
cargo test

# Shared library tests
cd shared
cargo test
```

### Code Formatting
```bash
cargo fmt --all
cargo clippy --all-targets --all-features
```

## Troubleshooting

### WebSocket Connection Failed
- Check firewall rules for port 8080
- Verify `DATABASE_URL` is correct
- Check backend logs: `RUST_LOG=debug cargo run`

### No Data Displayed
- Verify PostgreSQL permissions (see above)
- Check pg_stat_activity is enabled: `SHOW track_activities;`
- Ensure WAL functions are accessible

### Frontend Not Loading
- Verify `wasm-pack` built successfully
- Check browser console for WASM errors
- Ensure `pkg/` directory exists in static folder

## License

MIT License - See LICENSE file for details.

## Contributing

Contributions welcome! Please:
1. Fork the repository
2. Create a feature branch
3. Run `cargo fmt` and `cargo clippy`
4. Submit a pull request

---

Built with ❤️ and 🦀 by the Rust community.
