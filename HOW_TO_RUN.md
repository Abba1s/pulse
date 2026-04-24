# How To Run Pulse Locally

This guide shows the exact steps to run both services:
- Backend (Axum + WebSocket on port 8080)
- Frontend (Dioxus WASM served on port 3000)

## Prerequisites

Install:
- Rust (stable) with Cargo
- wasm-pack
- Node.js (for `npx http-server`)
- PostgreSQL (running locally)

## 1. Start PostgreSQL

Make sure PostgreSQL is running and accessible.

Default connection used by backend when `DATABASE_URL` is not set:

`postgres://postgres:postgres@localhost:5432/postgres`

If your credentials/database differ, set `DATABASE_URL` in your shell.

## 2. Build Frontend WASM

From repo root:

```bash
cd frontend
rustup target add wasm32-unknown-unknown
wasm-pack build --target web --dev
```

This generates frontend assets in `frontend/pkg/`.

## 3. Run Backend (Terminal 1)

### Windows PowerShell

```powershell
cd backend
$env:DATABASE_URL = "postgres://postgres:postgres@localhost:5432/postgres"  # optional if default works
cargo run --release
```

### macOS/Linux

```bash
cd backend
export DATABASE_URL="postgres://postgres:postgres@localhost:5432/postgres"   # optional if default works
cargo run --release
```

Expected log line:

`Server listening on 0.0.0.0:8080`

## 4. Serve Frontend (Terminal 2)

Serve from `frontend/pkg`:

```bash
cd frontend/pkg
npx -y http-server . -p 3000 -c-1
```

Open:

- http://localhost:3000
- or http://<your-lan-ip>:3000

## 5. Verify It Works

1. Backend health:
   - Open http://localhost:8080/health
   - Should return `OK`

2. Frontend loads:
   - Page should render dashboard UI (not just a static dark screen)

3. WebSocket connected:
   - In browser devtools console, you should see connection logs from the app

## Common Problems

## Port 3000 already in use

Stop existing node server and restart:

### Windows PowerShell

```powershell
Get-Process node -ErrorAction SilentlyContinue | Stop-Process -Force
cd frontend/pkg
npx -y http-server . -p 3000 -c-1
```

### macOS/Linux

```bash
pkill -f http-server || true
cd frontend/pkg
npx -y http-server . -p 3000 -c-1
```

## Backend cannot remove `pulse-backend.exe` (Access denied)

This means an old backend process is still running.

### Windows PowerShell

```powershell
Get-Process pulse-backend -ErrorAction SilentlyContinue | Stop-Process -Force
cd backend
cargo run --release
```

## Frontend shows blank/dark page

Check:
- You are serving from `frontend/pkg` (not another folder)
- `frontend/pkg/pulse_frontend.js` and `frontend/pkg/pulse_frontend_bg.wasm` exist
- Backend is running on port 8080
- Browser console for runtime errors

## WebSocket not connecting

If frontend and backend are on different hosts/ports, ensure frontend uses the correct backend host and port 8080.

## Browser shows `/_dioxus/hot_reload` failed and `to be in a dioxus runtime`

This indicates the browser loaded an older WASM bundle that was built with hot reload and outdated signal handling.

Fix steps:

```bash
cd frontend
wasm-pack build --target web --dev
```

Then:

1. Restart your static file server.
2. Hard refresh the page (`Ctrl+Shift+R`).
3. If needed, clear site data for `http://localhost:3000` and reload.

Expected result:

- No `/_dioxus/hot_reload` websocket attempts.
- No `to be in a dioxus runtime` panic.

## Quick Start (Two-Terminal Summary)

Terminal 1:

```bash
cd backend
cargo run --release
```

Terminal 2:

```bash
cd frontend
wasm-pack build --target web --dev
cd pkg
npx -y http-server . -p 3000 -c-1
```

Then open http://localhost:3000
