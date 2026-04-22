use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    response::IntoResponse,
    routing::get,
    Router,
};
use futures::stream::StreamExt;
use pulse_shared::{
    ActiveQuery, ConnectionInfo, QueryState, TableBloatInfo, WalDataPoint, WalMetrics, WsMessage,
};
use sqlx::{postgres::PgPoolOptions, PgPool, Row};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::broadcast,
    time::{interval, Instant},
};
use tower_http::{
    cors::{Any, CorsLayer},
    trace::TraceLayer,
};
use tracing::{error, info, warn};

/// Application state shared across handlers
#[derive(Clone)]
struct AppState {
    db_pool: PgPool,
    broadcast_tx: broadcast::Sender<WsMessage>,
    wal_history: Arc<Mutex<Vec<WalDataPoint>>>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Initialize tracing
    tracing_subscriber::fmt()
        .with_env_filter("info,pulse_backend=debug")
        .init();

    info!("Starting Pulse PostgreSQL Visualizer...");

    // Load environment variables
    dotenvy::dotenv().ok();

    // Get database URL
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:postgres@localhost:5432/postgres".to_string());

    info!("Connecting to PostgreSQL...");

    // Create database connection pool
    let db_pool = PgPoolOptions::new()
        .max_connections(5)
        .acquire_timeout(Duration::from_secs(3))
        .connect(&database_url)
        .await?;

    info!("Database connected successfully");

    // Test connection and get server info
    let server_version: String =
        sqlx::query_scalar("SELECT version()").fetch_one(&db_pool).await?;
    info!("PostgreSQL version: {}", server_version);

    // Create broadcast channel for WebSocket messages
    let (broadcast_tx, _) = broadcast::channel::<WsMessage>(100);

    // Shared WAL history (keep last 60 seconds)
    let wal_history = Arc::new(Mutex::new(Vec::with_capacity(60)));

    // Create application state
    let state = AppState {
        db_pool: db_pool.clone(),
        broadcast_tx: broadcast_tx.clone(),
        wal_history: wal_history.clone(),
    };

    // Spawn background tasks for metric collection
    let wal_state = state.clone();
    tokio::spawn(async move {
        wal_collector_task(wal_state).await;
    });

    let bloat_state = state.clone();
    tokio::spawn(async move {
        bloat_collector_task(bloat_state).await;
    });

    let query_state = state.clone();
    tokio::spawn(async move {
        query_collector_task(query_state).await;
    });

    // Build router
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let app = Router::new()
        .route("/ws", get(ws_handler))
        .route("/health", get(health_check))
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    // Start server
    let addr = SocketAddr::from(([0, 0, 0, 0], 8080));
    info!("Server listening on {}", addr);

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;

    Ok(())
}

/// Health check endpoint
// async fn health_check(State(state): State<AppState>) -> impl IntoResponse {
//     match sqlx::query("SELECT 1").fetch_one(&state.db_pool).await {
//         Ok(_) => "OK",
//         Err(_) => "ERROR",
//     }
// }

async fn health_check(State(state): State<AppState>) -> impl IntoResponse {
    let version: Result<String, _> =
        sqlx::query_scalar("SELECT version()")
            .fetch_one(&state.db_pool)
            .await;

    let db_name: Result<String, _> =
        sqlx::query_scalar("SELECT current_database()")
            .fetch_one(&state.db_pool)
            .await;

    let user: Result<String, _> =
        sqlx::query_scalar("SELECT current_user")
            .fetch_one(&state.db_pool)
            .await;

    match (version, db_name, user) {
        (Ok(v), Ok(db), Ok(u)) => format!(
            "OK\nDB: {}\nUser: {}\nVersion: {}",
            db, u, v
        ),
        _ => "ERROR".to_string(),
    }
}

/// WebSocket upgrade handler
async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
) -> impl IntoResponse {
    ws.on_upgrade(|socket| handle_socket(socket, state))
}

/// Handle WebSocket connection
async fn handle_socket(mut socket: WebSocket, state: AppState) {
    info!("New WebSocket connection established");

    // Get server info for handshake
    let server_version: String = match sqlx::query_scalar("SELECT version()")
        .fetch_one(&state.db_pool)
        .await
    {
        Ok(v) => v,
        Err(_) => "Unknown".to_string(),
    };

    let db_name: String = match sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&state.db_pool)
        .await
    {
        Ok(n) => n,
        Err(_) => "postgres".to_string(),
    };

    // Send connection info
    let conn_info = WsMessage::Connected(ConnectionInfo {
        server_version,
        server_time: chrono::Utc::now(),
        database_name: db_name,
        update_interval_ms: 500,
    });

    if let Ok(json) = serde_json::to_string(&conn_info) {
        let _ = socket.send(Message::Text(json)).await;
    }

    // Subscribe to broadcast channel
    let mut rx = state.broadcast_tx.subscribe();

    // Handle incoming messages and broadcast
    loop {
        tokio::select! {
            // Receive broadcast messages
            Ok(msg) = rx.recv() => {
                if let Ok(json) = serde_json::to_string(&msg) {
                    if socket.send(Message::Text(json)).await.is_err() {
                        break;
                    }
                }
            }
            // Handle client messages (ping/pong)
            Some(Ok(Message::Text(text))) = socket.next() => {
                if let Ok(ws_msg) = serde_json::from_str::<WsMessage>(&text) {
                    match ws_msg {
                        WsMessage::Ping => {
                            let pong = WsMessage::Pong;
                            if let Ok(json) = serde_json::to_string(&pong) {
                                let _ = socket.send(Message::Text(json)).await;
                            }
                        }
                        _ => {}
                    }
                }
            }
            // Connection closed
            else => {
                break;
            }
        }
    }

    info!("WebSocket connection closed");
}

/// WAL metrics collector - runs every 500ms
async fn wal_collector_task(state: AppState) {
    let mut ticker = interval(Duration::from_millis(500));
    let mut last_lsn: Option<i64> = None;
    let mut last_check_time = Instant::now();

    loop {
        ticker.tick().await;

        match collect_wal_metrics(&state.db_pool, &state.wal_history, &mut last_lsn, &mut last_check_time).await {
            Ok(metrics) => {
                // Update history
                {
                    let mut history = state.wal_history.lock().unwrap();
                    history.push(WalDataPoint {
                        timestamp: metrics.timestamp,
                        bytes_per_second: metrics.bytes_per_second,
                        xact_rate: metrics.xact_per_second,
                    });
                    // Keep only last 60 seconds (120 data points at 500ms interval)
                    if history.len() > 120 {
                        history.remove(0);
                    }
                }

                // Broadcast to all connected clients
                let msg = WsMessage::WalMetrics(metrics);
                let _ = state.broadcast_tx.send(msg);
            }
            Err(e) => {
                error!("Failed to collect WAL metrics: {}", e);
            }
        }
    }
}

/// Collect WAL metrics from PostgreSQL
async fn collect_wal_metrics(
    pool: &PgPool,
    wal_history: &Arc<Mutex<Vec<WalDataPoint>>>,
    last_lsn: &mut Option<i64>,
    last_check: &mut Instant,
) -> Result<WalMetrics, sqlx::Error> {
    let row = sqlx::query(
        r#"
        SELECT 
            pg_current_wal_lsn()::text as current_lsn,
            pg_wal_lsn_diff(pg_current_wal_lsn(), '0/00000000'::pg_lsn)::bigint as lsn_numeric,
            (SELECT count(*) FROM pg_stat_database WHERE stats_reset > now() - interval '1 second') as xact_count,
            EXISTS(SELECT 1 FROM pg_stat_activity WHERE wait_event_type = 'Checkpoint') as checkpoint_in_progress,
            COALESCE(
                EXTRACT(EPOCH FROM (now() - (SELECT stats_reset FROM pg_stat_database ORDER BY stats_reset DESC LIMIT 1)))::bigint,
                0
            ) as seconds_since_checkpoint
        "#,
    )
    .fetch_one(pool)
    .await?;

    let current_lsn = row.try_get::<String, _>("current_lsn")?;
    let lsn_numeric: i64 = row.try_get("lsn_numeric")?;
    let checkpoint_in_progress: bool = row.try_get("checkpoint_in_progress")?;
    let seconds_since_checkpoint: i64 = row.try_get("seconds_since_checkpoint")?;

    // Calculate bytes per second
    let now = Instant::now();
    let elapsed = now.duration_since(*last_check).as_secs_f64();
    let bytes_per_second = if let Some(prev_lsn) = last_lsn {
        if elapsed > 0.0 {
           ((lsn_numeric - *prev_lsn) as f64 / elapsed) as i64
        } else {
            0
        }
    } else {
        0
    };

    *last_lsn = Some(lsn_numeric);
    *last_check = now;

    // Get transaction rate
    let xact_per_second: f64 = sqlx::query_scalar(
        r#"
        SELECT COALESCE(
            (SUM(xact_commit + xact_rollback)::float / 
             NULLIF(EXTRACT(EPOCH FROM (now() - MIN(stats_reset))), 0)),
            0
        )
        FROM pg_stat_database
        WHERE stats_reset > now() - interval '1 minute'
        "#,
    )
    .fetch_one(pool)
    .await
    .unwrap_or(0.0);

    // Get history
    let history = {
        let guard = wal_history.lock().unwrap();
        guard.clone()
    };

    Ok(WalMetrics {
        timestamp: chrono::Utc::now(),
        current_lsn,
        lsn_numeric,
        bytes_per_second,
        xact_per_second,
        checkpoint_in_progress,
        seconds_since_checkpoint,
        history,
    })
}

/// Table bloat collector - runs every 10 seconds
async fn bloat_collector_task(state: AppState) {
    let mut ticker = interval(Duration::from_secs(10));

    loop {
        ticker.tick().await;

        match collect_table_bloat(&state.db_pool).await {
            Ok(bloat_data) => {
                let msg = WsMessage::TableBloat(bloat_data);
                let _ = state.broadcast_tx.send(msg);
            }
            Err(e) => {
                error!("Failed to collect table bloat: {}", e);
            }
        }
    }
}

/// Collect table bloat information
async fn collect_table_bloat(pool: &PgPool) -> Result<Vec<TableBloatInfo>, sqlx::Error> {
    let rows = sqlx::query(
        r#"
        SELECT 
            schemaname as schema,
            relname as table_name,
            n_live_tup as live_tuples,
            n_dead_tup as dead_tuples,
            CASE 
                WHEN n_live_tup + n_dead_tup > 0 
                THEN n_dead_tup::float / (n_live_tup + n_dead_tup)::float 
                ELSE 0 
            END as bloat_ratio,
            pg_total_relation_size(relid) as total_bytes,
            pg_size_pretty(pg_total_relation_size(relid)) as size_pretty,
            last_vacuum,
            last_autovacuum,
            COALESCE(seq_scan, 0) as seq_scans,
            COALESCE(idx_scan, 0) as idx_scans,
            CASE 
                WHEN n_tup_upd > 0 
                THEN COALESCE(n_tup_hot_upd, 0)::float / NULLIF(n_tup_upd, 0)
                ELSE 0 
            END as hot_update_ratio
        FROM pg_stat_user_tables
        WHERE schemaname NOT IN ('pg_catalog', 'information_schema')
        ORDER BY bloat_ratio DESC
        LIMIT 100
        "#,
    )
    .fetch_all(pool)
    .await?;

    let mut results = Vec::with_capacity(rows.len());

    for row in rows {
        results.push(TableBloatInfo {
            schema: row.try_get("schema")?,
            table_name: row.try_get("table_name")?,
            live_tuples: row.try_get("live_tuples")?,
            dead_tuples: row.try_get("dead_tuples")?,
            bloat_ratio: row.try_get("bloat_ratio")?,
            total_bytes: row.try_get("total_bytes")?,
            size_pretty: row.try_get("size_pretty")?,
            last_vacuum: row.try_get("last_vacuum")?,
            last_autovacuum: row.try_get("last_autovacuum")?,
            seq_scans: row.try_get("seq_scans")?,
            idx_scans: row.try_get("idx_scans")?,
            hot_update_ratio: row.try_get("hot_update_ratio")?,
        });
    }

    Ok(results)
}

/// Query stream collector - runs every 500ms
async fn query_collector_task(state: AppState) {
    let mut ticker = interval(Duration::from_millis(500));

    loop {
        ticker.tick().await;

        match collect_active_queries(&state.db_pool).await {
            Ok(queries) => {
                let msg = WsMessage::QueryStream(queries);
                let _ = state.broadcast_tx.send(msg);
            }
            Err(e) => {
                error!("Failed to collect active queries: {}", e);
            }
        }
    }
}

/// Collect active queries from pg_stat_activity
async fn collect_active_queries(pool: &PgPool) -> Result<Vec<ActiveQuery>, sqlx::Error> {
    let rows = sqlx::query(
        r#"
        SELECT 
            pid,
            query_id,
            usename,
            application_name,
            client_addr::text as client_addr,
            backend_start,
            xact_start,
            query_start,
            state,
            query,
            wait_event_type,
            wait_event
        FROM pg_stat_activity
        WHERE state IS NOT NULL
          AND pid != pg_backend_pid()
        ORDER BY 
            CASE state 
                WHEN 'active' THEN 1 
                WHEN 'idle in transaction' THEN 2 
                ELSE 3 
            END,
            query_start ASC NULLS LAST
        LIMIT 50
        "#,
    )
    .fetch_all(pool)
    .await?;

    let mut results = Vec::with_capacity(rows.len());

    for row in rows {
        let state_str: String = row.try_get("state")?;
        let state = match state_str.as_str() {
            "active" => QueryState::Active,
            "idle" => QueryState::Idle,
            "idle in transaction" => QueryState::IdleInTransaction,
            "idle in transaction (aborted)" => QueryState::IdleInTransactionAborted,
            "fastpath function call" => QueryState::FastpathFunctionCall,
            "disabled" => QueryState::Disabled,
            _ => QueryState::Unknown,
        };

        // Check if blocked
        let wait_event_type: Option<String> = row.try_get("wait_event_type")?;
        let final_state = if wait_event_type.as_deref() == Some("Lock") {
            QueryState::Blocked
        } else {
            state
        };

        results.push(ActiveQuery {
            pid: row.try_get("pid")?,
            query_id: row.try_get("query_id")?,
            usename: row.try_get("usename")?,
            application_name: row.try_get("application_name")?,
            client_addr: row.try_get("client_addr")?,
            backend_start: row.try_get("backend_start")?,
            xact_start: row.try_get("xact_start")?,
            query_start: row.try_get("query_start")?,
            state: final_state,
            query: row.try_get("query")?,
            wait_event_type,
            wait_event: row.try_get("wait_event")?,
        });
    }

    Ok(results)
}
