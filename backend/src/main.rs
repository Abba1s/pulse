use axum::{
    extract::{
        Path,
        Query,
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    Json,
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post, put},
    Router,
};
use futures::stream::StreamExt;
use pulse_shared::{
    ActiveQuery, AlertEvent, AlertRule, CapacityProjection, ComparisonOp, Condition,
    ConnectionInfo, CostOverlay, MetricSource, Outcome, PressureLevel, QueryState,
    RemediationCategory, RemediationRecommendation, ResourcePressure, ResourceType, SafetyLevel,
    Severity, TableBloatInfo, ThresholdCondition, WalDataPoint, WalMetrics, WsMessage,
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
use uuid::Uuid;
use serde::{Deserialize, Serialize};

/// Application state shared across handlers
#[derive(Clone)]
struct AppState {
    db_pool: PgPool,
    broadcast_tx: broadcast::Sender<WsMessage>,
    wal_history: Arc<Mutex<Vec<WalDataPoint>>>,
    latest_wal: Arc<Mutex<Option<WalMetrics>>>,
    latest_bloat: Arc<Mutex<Vec<TableBloatInfo>>>,
    latest_queries: Arc<Mutex<Vec<ActiveQuery>>>,
    alert_engine: Arc<AlertEngine>,
    recommendation_engine: Arc<RecommendationEngine>,
    cost_engine: Arc<CostEngine>,
}

#[derive(Default)]
struct AlertEngine {
    rules: Mutex<Vec<AlertRule>>,
    events: Mutex<Vec<AlertEvent>>,
    dedup_window: Mutex<HashMap<(Uuid, String), chrono::DateTime<chrono::Utc>>>,
}

#[derive(Default)]
struct RecommendationEngine {
    recommendations: Mutex<Vec<RemediationRecommendation>>,
    dedup_window: Mutex<HashMap<(RemediationCategory, String), chrono::DateTime<chrono::Utc>>>,
}

struct CostEngine {
    config: Mutex<CostConfig>,
    latest_overlay: Mutex<Option<CostOverlay>>,
    history: Mutex<Vec<CostOverlay>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CostConfig {
    instance_id: String,
    region: String,
    currency: String,
    base_monthly_cost: f64,
    storage_cost_per_gb: f64,
    iops_baseline: f64,
    vcpu: f64,
    memory_gb: f64,
}

impl Default for CostConfig {
    fn default() -> Self {
        Self {
            instance_id: "db.r6g.xlarge".to_string(),
            region: "us-east-1".to_string(),
            currency: "USD".to_string(),
            base_monthly_cost: 847.0,
            storage_cost_per_gb: 0.12,
            iops_baseline: 3000.0,
            vcpu: 4.0,
            memory_gb: 32.0,
        }
    }
}

#[derive(Debug, Deserialize)]
struct ProjectionQuery {
    horizon_days: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct ConfigureCostRequest {
    instance_id: Option<String>,
    region: Option<String>,
    currency: Option<String>,
    base_monthly_cost: Option<f64>,
    storage_cost_per_gb: Option<f64>,
    iops_baseline: Option<f64>,
    vcpu: Option<f64>,
    memory_gb: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct AlertFilter {
    status: Option<String>,
    severity: Option<Severity>,
}

#[derive(Debug, Deserialize)]
struct CreateRuleRequest {
    name: String,
    metric_source: MetricSource,
    metric: String,
    op: ComparisonOp,
    value: f64,
    severity: Severity,
    cooldown_secs: u64,
    enabled: bool,
}

#[derive(Debug, Deserialize)]
struct UpdateRuleRequest {
    name: Option<String>,
    metric_source: Option<MetricSource>,
    metric: Option<String>,
    op: Option<ComparisonOp>,
    value: Option<f64>,
    severity: Option<Severity>,
    cooldown_secs: Option<u64>,
    enabled: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct ApplyRecommendationRequest {
    applied_by: Option<String>,
}

impl AlertEngine {
    fn load_rules(&self, rules: Vec<AlertRule>) {
        let mut guard = self.rules.lock().unwrap();
        *guard = rules;
    }

    fn load_events(&self, events: Vec<AlertEvent>) {
        let mut guard = self.events.lock().unwrap();
        *guard = events;
    }

    fn rules(&self) -> Vec<AlertRule> {
        self.rules.lock().unwrap().clone()
    }

    fn events(&self) -> Vec<AlertEvent> {
        self.events.lock().unwrap().clone()
    }

    fn replace_rules(&self, rules: Vec<AlertRule>) {
        let mut guard = self.rules.lock().unwrap();
        *guard = rules;
    }

    fn upsert_rule(&self, rule: AlertRule) -> AlertRule {
        let mut rules = self.rules.lock().unwrap();
        if let Some(existing) = rules.iter_mut().find(|r| r.id == rule.id) {
            *existing = rule.clone();
            return rule;
        }
        rules.push(rule.clone());
        rule
    }

    fn delete_rule(&self, id: Uuid) -> bool {
        let mut rules = self.rules.lock().unwrap();
        let before = rules.len();
        rules.retain(|rule| rule.id != id);
        before != rules.len()
    }

    fn push_event(&self, event: AlertEvent) {
        let mut events = self.events.lock().unwrap();
        events.push(event);
        if events.len() > 1000 {
            let drain_count = events.len().saturating_sub(1000);
            events.drain(0..drain_count);
        }
    }

    fn acknowledge_event(&self, alert_id: Uuid) -> Option<AlertEvent> {
        let now = chrono::Utc::now();
        let mut events = self.events.lock().unwrap();
        let event = events.iter_mut().find(|event| event.id == alert_id)?;
        if event.acknowledged_at.is_none() {
            event.acknowledged_at = Some(now);
        }
        Some(event.clone())
    }

    fn resolve_event(&self, alert_id: Uuid) -> Option<AlertEvent> {
        let now = chrono::Utc::now();
        let mut events = self.events.lock().unwrap();
        let event = events.iter_mut().find(|event| event.id == alert_id)?;
        if event.resolved_at.is_none() {
            event.resolved_at = Some(now);
        }
        Some(event.clone())
    }

    fn should_emit(&self, rule: &AlertRule, resource: &str, now: chrono::DateTime<chrono::Utc>) -> bool {
        let mut dedup = self.dedup_window.lock().unwrap();
        let key = (rule.id, resource.to_string());
        if let Some(last) = dedup.get(&key) {
            let elapsed = now.signed_duration_since(*last).num_seconds();
            if elapsed >= 0 && (elapsed as u64) < rule.cooldown_secs {
                return false;
            }
        }
        dedup.insert(key, now);
        true
    }
}

impl RecommendationEngine {
    fn load_recommendations(&self, recommendations: Vec<RemediationRecommendation>) {
        let mut guard = self.recommendations.lock().unwrap();
        *guard = recommendations;
    }

    fn list(&self) -> Vec<RemediationRecommendation> {
        self.recommendations.lock().unwrap().clone()
    }

    fn push(&self, recommendation: RemediationRecommendation) {
        let mut recs = self.recommendations.lock().unwrap();
        recs.push(recommendation);
        if recs.len() > 1000 {
            let drain_count = recs.len().saturating_sub(1000);
            recs.drain(0..drain_count);
        }
    }

    fn should_emit(
        &self,
        category: RemediationCategory,
        resource: &str,
        now: chrono::DateTime<chrono::Utc>,
        cooldown_secs: u64,
    ) -> bool {
        let mut dedup = self.dedup_window.lock().unwrap();
        let key = (category, resource.to_string());
        if let Some(last) = dedup.get(&key) {
            let elapsed = now.signed_duration_since(*last).num_seconds();
            if elapsed >= 0 && (elapsed as u64) < cooldown_secs {
                return false;
            }
        }
        dedup.insert(key, now);
        true
    }

    fn apply_safe(&self, id: Uuid, applied_by: Option<String>) -> Result<RemediationRecommendation, &'static str> {
        let mut recs = self.recommendations.lock().unwrap();
        let Some(rec) = recs.iter_mut().find(|rec| rec.id == id) else {
            return Err("recommendation not found");
        };

        if rec.safety_level != SafetyLevel::Safe {
            return Err("only Safe recommendations can be auto-applied");
        }

        rec.applied_at = Some(chrono::Utc::now());
        rec.applied_by = applied_by.or_else(|| Some("system".to_string()));
        rec.outcome = Some(Outcome::Success);
        Ok(rec.clone())
    }

    fn dismiss(&self, id: Uuid) -> Result<RemediationRecommendation, &'static str> {
        let mut recs = self.recommendations.lock().unwrap();
        let Some(rec) = recs.iter_mut().find(|rec| rec.id == id) else {
            return Err("recommendation not found");
        };

        rec.applied_at = Some(chrono::Utc::now());
        rec.applied_by = Some("dismissed".to_string());
        rec.outcome = Some(Outcome::Dismissed);
        Ok(rec.clone())
    }

    fn stats(&self) -> (usize, usize, usize) {
        let recs = self.recommendations.lock().unwrap();
        let total = recs.len();
        let applied = recs.iter().filter(|rec| rec.applied_at.is_some()).count();
        let success = recs
            .iter()
            .filter(|rec| rec.outcome.as_ref() == Some(&Outcome::Success))
            .count();
        (total, applied, success)
    }
}

impl CostEngine {
    fn new() -> Self {
        Self {
            config: Mutex::new(CostConfig::default()),
            latest_overlay: Mutex::new(None),
            history: Mutex::new(Vec::new()),
        }
    }

    fn update_overlay(&self, overlay: CostOverlay) {
        *self.latest_overlay.lock().unwrap() = Some(overlay.clone());
        let mut history = self.history.lock().unwrap();
        history.push(overlay);
        if history.len() > 2000 {
            let drain_count = history.len().saturating_sub(2000);
            history.drain(0..drain_count);
        }
    }

    fn latest_overlay(&self) -> Option<CostOverlay> {
        self.latest_overlay.lock().unwrap().clone()
    }

    fn projection(&self, horizon_days: u32) -> Option<CapacityProjection> {
        let history = self.history.lock().unwrap();
        let latest = history.last()?;
        latest.projection.as_ref().map(|projection| CapacityProjection {
            horizon_days,
            projected_storage_gb: projection.projected_storage_gb,
            projected_iops_peak: projection.projected_iops_peak,
            recommended_instance_tier: projection.recommended_instance_tier.clone(),
            estimated_cost_delta: projection.estimated_cost_delta,
        })
    }

    fn pricing_sheet(&self) -> serde_json::Value {
        let cfg = self.config.lock().unwrap().clone();
        serde_json::json!({
            "region": cfg.region,
            "currency": cfg.currency,
            "tiers": [
                {"instance_id":"db.r6g.xlarge","base_monthly_cost":847.0,"vcpu":4,"memory_gb":32},
                {"instance_id":"db.r6g.2xlarge","base_monthly_cost":1694.0,"vcpu":8,"memory_gb":64},
                {"instance_id":"db.r6g.4xlarge","base_monthly_cost":3388.0,"vcpu":16,"memory_gb":128}
            ]
        })
    }

    fn update_config(&self, update: ConfigureCostRequest) -> CostConfig {
        let mut cfg = self.config.lock().unwrap();
        if let Some(value) = update.instance_id { cfg.instance_id = value; }
        if let Some(value) = update.region { cfg.region = value; }
        if let Some(value) = update.currency { cfg.currency = value; }
        if let Some(value) = update.base_monthly_cost { cfg.base_monthly_cost = value.max(0.0); }
        if let Some(value) = update.storage_cost_per_gb { cfg.storage_cost_per_gb = value.max(0.0); }
        if let Some(value) = update.iops_baseline { cfg.iops_baseline = value.max(1.0); }
        if let Some(value) = update.vcpu { cfg.vcpu = value.max(1.0); }
        if let Some(value) = update.memory_gb { cfg.memory_gb = value.max(1.0); }
        cfg.clone()
    }

    fn config(&self) -> CostConfig {
        self.config.lock().unwrap().clone()
    }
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
    let latest_wal = Arc::new(Mutex::new(None));
    let latest_bloat = Arc::new(Mutex::new(Vec::new()));
    let latest_queries = Arc::new(Mutex::new(Vec::new()));
    let alert_engine = Arc::new(AlertEngine::default());
    let recommendation_engine = Arc::new(RecommendationEngine::default());
    let cost_engine = Arc::new(CostEngine::new());

    init_alert_tables(&db_pool).await?;
    init_recommendation_tables(&db_pool).await?;
    let mut existing_rules = load_alert_rules_from_db(&db_pool).await?;
    if existing_rules.is_empty() {
        let defaults = default_alert_rules();
        for rule in &defaults {
            if let Err(err) = persist_rule(&db_pool, rule).await {
                warn!("failed to seed default rule {}: {}", rule.name, err);
            }
        }
        existing_rules = defaults;
    }
    let existing_events = load_recent_alert_events_from_db(&db_pool).await?;
    let existing_recommendations = load_recommendations_from_db(&db_pool).await?;
    alert_engine.load_rules(existing_rules);
    alert_engine.load_events(existing_events);
    recommendation_engine.load_recommendations(existing_recommendations);

    // Create application state
    let state = AppState {
        db_pool: db_pool.clone(),
        broadcast_tx: broadcast_tx.clone(),
        wal_history: wal_history.clone(),
        latest_wal,
        latest_bloat,
        latest_queries,
        alert_engine,
        recommendation_engine,
        cost_engine,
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
        .route("/api/alerts", get(list_alerts))
        .route("/api/alerts/:id/acknowledge", post(acknowledge_alert))
        .route("/api/alerts/:id/resolve", post(resolve_alert))
        .route("/api/rules", get(list_rules).post(create_rule))
        .route("/api/rules/:id", put(update_rule).delete(delete_rule))
        .route("/api/recommendations", get(list_recommendations))
        .route("/api/recommendations/:id/apply", post(apply_recommendation))
        .route("/api/recommendations/:id/dismiss", post(dismiss_recommendation))
        .route("/api/recommendations/stats", get(recommendation_stats))
        .route("/api/cost/overlay", get(get_cost_overlay))
        .route("/api/cost/projection", get(get_cost_projection))
        .route("/api/cost/pricing", get(get_cost_pricing))
        .route("/api/cost/configure", post(configure_cost))
        .route("/admin/rules/reload", post(reload_rules))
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
                        WsMessage::AlertAcknowledged { alert_id } => {
                            if let Some(event) = state.alert_engine.acknowledge_event(alert_id) {
                                if let Err(err) = persist_alert_ack(&state.db_pool, &event).await {
                                    warn!("failed to persist alert ack: {}", err);
                                }
                                let _ = state.broadcast_tx.send(WsMessage::AlertAcknowledged { alert_id });
                            }
                        }
                        WsMessage::AlertResolved { alert_id } => {
                            if let Some(event) = state.alert_engine.resolve_event(alert_id) {
                                if let Err(err) = persist_alert_resolve(&state.db_pool, &event).await {
                                    warn!("failed to persist alert resolve: {}", err);
                                }
                                let _ = state.broadcast_tx.send(WsMessage::AlertResolved { alert_id });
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
                {
                    let mut latest = state.latest_wal.lock().unwrap();
                    *latest = Some(metrics.clone());
                }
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

                evaluate_wal_alerts(&state, &metrics).await;

                // Broadcast to all connected clients
                let msg = WsMessage::WalMetrics(metrics);
                let _ = state.broadcast_tx.send(msg);

                maybe_update_cost_overlay(&state);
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
                {
                    let mut latest = state.latest_bloat.lock().unwrap();
                    *latest = bloat_data.clone();
                }
                evaluate_bloat_alerts(&state, &bloat_data).await;

                let msg = WsMessage::TableBloat(bloat_data);
                let _ = state.broadcast_tx.send(msg);

                maybe_update_cost_overlay(&state);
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
                {
                    let mut latest = state.latest_queries.lock().unwrap();
                    *latest = queries.clone();
                }
                evaluate_query_alerts(&state, &queries).await;

                let msg = WsMessage::QueryStream(queries);
                let _ = state.broadcast_tx.send(msg);

                maybe_update_cost_overlay(&state);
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

async fn evaluate_wal_alerts(state: &AppState, metrics: &WalMetrics) {
    let rules = state.alert_engine.rules();
    for rule in rules {
        if !rule.enabled || rule.metric_source != MetricSource::WalMetrics {
            continue;
        }

        let Some(value) = evaluate_wal_metric(metrics, &rule.condition) else {
            continue;
        };

        if condition_matches(value, &rule.condition) {
            let message = format!(
                "{} breached: value {:.2} crossed threshold",
                rule.name, value
            );
            let _ = fire_alert(state, &rule, "postgresql-cluster", message).await;
        }
    }
}

async fn evaluate_bloat_alerts(state: &AppState, tables: &[TableBloatInfo]) {
    let rules = state.alert_engine.rules();
    for rule in rules {
        if !rule.enabled || rule.metric_source != MetricSource::TableBloat {
            continue;
        }

        for table in tables {
            let Some(value) = evaluate_bloat_metric(table, &rule.condition) else {
                continue;
            };

            if condition_matches(value, &rule.condition) {
                let resource = format!("{}.{}", table.schema, table.table_name);
                let message = format!(
                    "{} breached on {}: value {:.4}",
                    rule.name, resource, value
                );
                let _ = fire_alert(state, &rule, &resource, message).await;
            }
        }
    }
}

async fn evaluate_query_alerts(state: &AppState, queries: &[ActiveQuery]) {
    let rules = state.alert_engine.rules();
    for rule in rules {
        if !rule.enabled || rule.metric_source != MetricSource::QueryStream {
            continue;
        }

        for query in queries {
            let Some(value) = evaluate_query_metric(query, &rule.condition) else {
                continue;
            };

            if condition_matches(value, &rule.condition) {
                let resource = format!("pid:{}", query.pid);
                let message = format!("{} breached on {}: value {:.2}", rule.name, resource, value);
                let _ = fire_alert(state, &rule, &resource, message).await;
            }
        }
    }
}

fn evaluate_wal_metric(metrics: &WalMetrics, condition: &Condition) -> Option<f64> {
    let Condition::Threshold(threshold) = condition;
    match threshold.metric.as_str() {
        "wal.bytes_per_second" => Some(metrics.bytes_per_second as f64),
        "wal.xact_per_second" => Some(metrics.xact_per_second),
        "wal.seconds_since_checkpoint" => Some(metrics.seconds_since_checkpoint as f64),
        _ => None,
    }
}

fn evaluate_bloat_metric(table: &TableBloatInfo, condition: &Condition) -> Option<f64> {
    let Condition::Threshold(threshold) = condition;
    match threshold.metric.as_str() {
        "table.bloat_ratio" => Some(table.bloat_ratio),
        "table.dead_tuples" => Some(table.dead_tuples as f64),
        "table.total_bytes" => Some(table.total_bytes as f64),
        _ => None,
    }
}

fn evaluate_query_metric(query: &ActiveQuery, condition: &Condition) -> Option<f64> {
    let Condition::Threshold(threshold) = condition;
    match threshold.metric.as_str() {
        "query.duration_ms" => Some(query.duration_ms() as f64),
        "query.blocked" => Some((query.state == QueryState::Blocked) as i32 as f64),
        _ => None,
    }
}

fn condition_matches(value: f64, condition: &Condition) -> bool {
    let Condition::Threshold(threshold) = condition;
    match threshold.op {
        ComparisonOp::GreaterThan => value > threshold.value,
        ComparisonOp::LessThan => value < threshold.value,
    }
}

async fn fire_alert(
    state: &AppState,
    rule: &AlertRule,
    resource: &str,
    message: String,
) -> Result<(), sqlx::Error> {
    let now = chrono::Utc::now();
    if !state.alert_engine.should_emit(rule, resource, now) {
        return Ok(());
    }

    let event = AlertEvent {
        id: Uuid::new_v4(),
        rule_id: rule.id,
        severity: rule.severity,
        resource: resource.to_string(),
        message,
        fired_at: now,
        acknowledged_at: None,
        resolved_at: None,
        routed_to: Vec::new(),
    };

    persist_alert_event(&state.db_pool, &event).await?;
    state.alert_engine.push_event(event.clone());
    let _ = state.broadcast_tx.send(WsMessage::AlertFired(event));

    if let Some(recommendation) = build_recommendation_for_rule(rule, &resource.to_string()) {
        let now = chrono::Utc::now();
        if state.recommendation_engine.should_emit(
            recommendation.category,
            &recommendation.suggested_action,
            now,
            60,
        ) {
            persist_recommendation(&state.db_pool, &recommendation).await?;
            state.recommendation_engine.push(recommendation.clone());
            let _ = state
                .broadcast_tx
                .send(WsMessage::RecommendationGenerated(recommendation));
        }
    }

    Ok(())
}

async fn init_alert_tables(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS alert_rules (
            id UUID PRIMARY KEY,
            name TEXT NOT NULL,
            metric_source TEXT NOT NULL,
            condition JSONB NOT NULL,
            severity TEXT NOT NULL,
            cooldown_secs BIGINT NOT NULL,
            enabled BOOLEAN NOT NULL DEFAULT TRUE,
            updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )
        "#,
    )
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS alert_events (
            id UUID PRIMARY KEY,
            rule_id UUID NOT NULL,
            severity TEXT NOT NULL,
            resource TEXT NOT NULL,
            message TEXT NOT NULL,
            fired_at TIMESTAMPTZ NOT NULL,
            acknowledged_at TIMESTAMPTZ,
            resolved_at TIMESTAMPTZ,
            routed_to JSONB NOT NULL DEFAULT '[]'::jsonb
        )
        "#,
    )
    .execute(pool)
    .await?;

    Ok(())
}

async fn load_alert_rules_from_db(pool: &PgPool) -> Result<Vec<AlertRule>, sqlx::Error> {
    let rows = sqlx::query(
        r#"
        SELECT id, name, metric_source, condition, severity, cooldown_secs, enabled
        FROM alert_rules
        ORDER BY name ASC
        "#,
    )
    .fetch_all(pool)
    .await?;

    let mut rules = Vec::with_capacity(rows.len());
    for row in rows {
        let metric_source_raw: String = row.try_get("metric_source")?;
        let severity_raw: String = row.try_get("severity")?;
        let condition_json: serde_json::Value = row.try_get("condition")?;

        let condition = serde_json::from_value::<Condition>(condition_json)
            .unwrap_or_else(|_| Condition::Threshold(ThresholdCondition {
                metric: "wal.bytes_per_second".to_string(),
                op: ComparisonOp::GreaterThan,
                value: 0.0,
            }));

        rules.push(AlertRule {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            metric_source: parse_metric_source(&metric_source_raw),
            condition,
            severity: parse_severity(&severity_raw),
            cooldown_secs: row.try_get::<i64, _>("cooldown_secs")?.max(0) as u64,
            enabled: row.try_get("enabled")?,
        });
    }

    Ok(rules)
}

async fn load_recent_alert_events_from_db(pool: &PgPool) -> Result<Vec<AlertEvent>, sqlx::Error> {
    let rows = sqlx::query(
        r#"
        SELECT id, rule_id, severity, resource, message, fired_at, acknowledged_at, resolved_at, routed_to
        FROM alert_events
        ORDER BY fired_at DESC
        LIMIT 500
        "#,
    )
    .fetch_all(pool)
    .await?;

    let mut events = Vec::with_capacity(rows.len());
    for row in rows {
        let severity_raw: String = row.try_get("severity")?;
        let routed_to_json: serde_json::Value = row.try_get("routed_to")?;
        let routed_to = serde_json::from_value(routed_to_json).unwrap_or_default();
        events.push(AlertEvent {
            id: row.try_get("id")?,
            rule_id: row.try_get("rule_id")?,
            severity: parse_severity(&severity_raw),
            resource: row.try_get("resource")?,
            message: row.try_get("message")?,
            fired_at: row.try_get("fired_at")?,
            acknowledged_at: row.try_get("acknowledged_at")?,
            resolved_at: row.try_get("resolved_at")?,
            routed_to,
        });
    }

    Ok(events)
}

async fn persist_rule(pool: &PgPool, rule: &AlertRule) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        INSERT INTO alert_rules (id, name, metric_source, condition, severity, cooldown_secs, enabled, updated_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, NOW())
        ON CONFLICT (id) DO UPDATE SET
            name = EXCLUDED.name,
            metric_source = EXCLUDED.metric_source,
            condition = EXCLUDED.condition,
            severity = EXCLUDED.severity,
            cooldown_secs = EXCLUDED.cooldown_secs,
            enabled = EXCLUDED.enabled,
            updated_at = NOW()
        "#,
    )
    .bind(rule.id)
    .bind(&rule.name)
    .bind(metric_source_to_db(rule.metric_source))
    .bind(serde_json::to_value(&rule.condition).unwrap_or(serde_json::json!({})))
    .bind(severity_to_db(rule.severity))
    .bind(rule.cooldown_secs as i64)
    .bind(rule.enabled)
    .execute(pool)
    .await?;

    Ok(())
}

async fn delete_rule_from_db(pool: &PgPool, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM alert_rules WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

async fn persist_alert_event(pool: &PgPool, event: &AlertEvent) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        INSERT INTO alert_events (id, rule_id, severity, resource, message, fired_at, acknowledged_at, resolved_at, routed_to)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        "#,
    )
    .bind(event.id)
    .bind(event.rule_id)
    .bind(severity_to_db(event.severity))
    .bind(&event.resource)
    .bind(&event.message)
    .bind(event.fired_at)
    .bind(event.acknowledged_at)
    .bind(event.resolved_at)
    .bind(serde_json::to_value(&event.routed_to).unwrap_or(serde_json::json!([])))
    .execute(pool)
    .await?;
    Ok(())
}

async fn persist_alert_ack(pool: &PgPool, event: &AlertEvent) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE alert_events SET acknowledged_at = $2 WHERE id = $1")
        .bind(event.id)
        .bind(event.acknowledged_at)
        .execute(pool)
        .await?;
    Ok(())
}

async fn persist_alert_resolve(pool: &PgPool, event: &AlertEvent) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE alert_events SET resolved_at = $2 WHERE id = $1")
        .bind(event.id)
        .bind(event.resolved_at)
        .execute(pool)
        .await?;
    Ok(())
}

async fn list_alerts(
    State(state): State<AppState>,
    Query(filter): Query<AlertFilter>,
) -> impl IntoResponse {
    let mut events = state.alert_engine.events();

    if let Some(status) = filter.status {
        let normalized = status.to_lowercase();
        events.retain(|event| match normalized.as_str() {
            "active" => event.resolved_at.is_none(),
            "resolved" => event.resolved_at.is_some(),
            "acknowledged" => event.acknowledged_at.is_some(),
            _ => true,
        });
    }

    if let Some(severity) = filter.severity {
        events.retain(|event| event.severity == severity);
    }

    events.sort_by(|a, b| b.fired_at.cmp(&a.fired_at));
    Json(events)
}

async fn acknowledge_alert(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> impl IntoResponse {
    match state.alert_engine.acknowledge_event(id) {
        Some(event) => {
            if let Err(err) = persist_alert_ack(&state.db_pool, &event).await {
                error!("failed persisting ack: {}", err);
                return (StatusCode::INTERNAL_SERVER_ERROR, "failed to acknowledge").into_response();
            }
            let _ = state.broadcast_tx.send(WsMessage::AlertAcknowledged { alert_id: id });
            (StatusCode::OK, Json(event)).into_response()
        }
        None => (StatusCode::NOT_FOUND, "alert not found").into_response(),
    }
}

async fn resolve_alert(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> impl IntoResponse {
    match state.alert_engine.resolve_event(id) {
        Some(event) => {
            if let Err(err) = persist_alert_resolve(&state.db_pool, &event).await {
                error!("failed persisting resolve: {}", err);
                return (StatusCode::INTERNAL_SERVER_ERROR, "failed to resolve").into_response();
            }
            let _ = state.broadcast_tx.send(WsMessage::AlertResolved { alert_id: id });
            (StatusCode::OK, Json(event)).into_response()
        }
        None => (StatusCode::NOT_FOUND, "alert not found").into_response(),
    }
}

async fn list_rules(State(state): State<AppState>) -> impl IntoResponse {
    Json(state.alert_engine.rules())
}

async fn create_rule(
    State(state): State<AppState>,
    Json(payload): Json<CreateRuleRequest>,
) -> impl IntoResponse {
    let rule = AlertRule {
        id: Uuid::new_v4(),
        name: payload.name,
        metric_source: payload.metric_source,
        condition: Condition::Threshold(ThresholdCondition {
            metric: payload.metric,
            op: payload.op,
            value: payload.value,
        }),
        severity: payload.severity,
        cooldown_secs: payload.cooldown_secs,
        enabled: payload.enabled,
    };

    if let Err(err) = persist_rule(&state.db_pool, &rule).await {
        error!("failed creating rule: {}", err);
        return (StatusCode::INTERNAL_SERVER_ERROR, "failed to create rule").into_response();
    }

    let created = state.alert_engine.upsert_rule(rule);
    (StatusCode::CREATED, Json(created)).into_response()
}

async fn update_rule(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(payload): Json<UpdateRuleRequest>,
) -> impl IntoResponse {
    let mut rules = state.alert_engine.rules();
    let Some(index) = rules.iter().position(|rule| rule.id == id) else {
        return (StatusCode::NOT_FOUND, "rule not found").into_response();
    };

    let mut updated = rules[index].clone();

    if let Some(name) = payload.name {
        updated.name = name;
    }
    if let Some(metric_source) = payload.metric_source {
        updated.metric_source = metric_source;
    }
    if let Some(severity) = payload.severity {
        updated.severity = severity;
    }
    if let Some(cooldown_secs) = payload.cooldown_secs {
        updated.cooldown_secs = cooldown_secs;
    }
    if let Some(enabled) = payload.enabled {
        updated.enabled = enabled;
    }

    let Condition::Threshold(ref mut threshold) = updated.condition;
    if let Some(metric) = payload.metric {
        threshold.metric = metric;
    }
    if let Some(op) = payload.op {
        threshold.op = op;
    }
    if let Some(value) = payload.value {
        threshold.value = value;
    }

    if let Err(err) = persist_rule(&state.db_pool, &updated).await {
        error!("failed updating rule: {}", err);
        return (StatusCode::INTERNAL_SERVER_ERROR, "failed to update rule").into_response();
    }

    rules[index] = updated.clone();
    state.alert_engine.replace_rules(rules);
    (StatusCode::OK, Json(updated)).into_response()
}

async fn delete_rule(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> impl IntoResponse {
    if !state.alert_engine.delete_rule(id) {
        return (StatusCode::NOT_FOUND, "rule not found").into_response();
    }

    if let Err(err) = delete_rule_from_db(&state.db_pool, id).await {
        error!("failed deleting rule: {}", err);
        return (StatusCode::INTERNAL_SERVER_ERROR, "failed to delete rule").into_response();
    }

    StatusCode::NO_CONTENT.into_response()
}

async fn reload_rules(State(state): State<AppState>) -> impl IntoResponse {
    match load_alert_rules_from_db(&state.db_pool).await {
        Ok(rules) => {
            let count = rules.len();
            state.alert_engine.load_rules(rules);
            (StatusCode::OK, format!("reloaded {} rules", count)).into_response()
        }
        Err(err) => {
            error!("failed reloading rules: {}", err);
            (StatusCode::INTERNAL_SERVER_ERROR, "failed to reload rules").into_response()
        }
    }
}

fn build_recommendation_for_rule(
    rule: &AlertRule,
    resource: &String,
) -> Option<RemediationRecommendation> {
    let (category, safety_level, description, suggested_action, impact_estimate) = match rule.metric_source {
        MetricSource::TableBloat => (
            RemediationCategory::VacuumBloat,
            SafetyLevel::Safe,
            format!("Bloat pressure detected on {}.", resource),
            format!("VACUUM ANALYZE {}", resource),
            Some("Estimated 20-40% reduction in dead tuple scans".to_string()),
        ),
        MetricSource::WalMetrics => (
            RemediationCategory::TuneCheckpoint,
            SafetyLevel::Caution,
            "Sustained WAL pressure indicates checkpoint stress.".to_string(),
            "Review max_wal_size and checkpoint_timeout; compare with baseline".to_string(),
            Some("Estimated reduction in write amplification during spikes".to_string()),
        ),
        MetricSource::QueryStream => (
            RemediationCategory::KillLongQuery,
            SafetyLevel::Danger,
            format!("Long-running or blocked query detected: {}.", resource),
            format!("Investigate owner and consider pg_terminate_backend for {}", resource),
            Some("Potential immediate release of lock contention".to_string()),
        ),
    };

    let confidence = remediation_confidence_score(rule.severity, 0.72, 12);
    Some(RemediationRecommendation {
        id: Uuid::new_v4(),
        alert_id: None,
        category,
        description,
        suggested_action,
        confidence,
        impact_estimate,
        safety_level,
        created_at: chrono::Utc::now(),
        applied_at: None,
        applied_by: None,
        outcome: None,
    })
}

fn remediation_confidence_score(
    severity: Severity,
    historical_accuracy: f64,
    data_points: usize,
) -> u8 {
    let severity_weight = match severity {
        Severity::Info => 0.45,
        Severity::Warning => 0.65,
        Severity::Critical => 0.82,
    };
    let sample_weight = (data_points as f64 / 20.0).clamp(0.0, 1.0);
    let historical = historical_accuracy.clamp(0.0, 1.0);
    let score = (severity_weight * 0.45 + sample_weight * 0.25 + historical * 0.30) * 100.0;
    score.round().clamp(0.0, 100.0) as u8
}

async fn init_recommendation_tables(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS recommendations (
            id UUID PRIMARY KEY,
            alert_id UUID,
            category TEXT NOT NULL,
            description TEXT NOT NULL,
            suggested_action TEXT NOT NULL,
            confidence SMALLINT NOT NULL,
            impact_estimate TEXT,
            safety_level TEXT NOT NULL,
            created_at TIMESTAMPTZ NOT NULL,
            applied_at TIMESTAMPTZ,
            applied_by TEXT,
            outcome TEXT
        )
        "#,
    )
    .execute(pool)
    .await?;

    Ok(())
}

async fn load_recommendations_from_db(pool: &PgPool) -> Result<Vec<RemediationRecommendation>, sqlx::Error> {
    let rows = sqlx::query(
        r#"
        SELECT id, alert_id, category, description, suggested_action, confidence, impact_estimate,
               safety_level, created_at, applied_at, applied_by, outcome
        FROM recommendations
        ORDER BY created_at DESC
        LIMIT 500
        "#,
    )
    .fetch_all(pool)
    .await?;

    let mut recommendations = Vec::with_capacity(rows.len());
    for row in rows {
        let category_raw: String = row.try_get("category")?;
        let safety_raw: String = row.try_get("safety_level")?;
        let outcome_raw: Option<String> = row.try_get("outcome")?;
        recommendations.push(RemediationRecommendation {
            id: row.try_get("id")?,
            alert_id: row.try_get("alert_id")?,
            category: parse_remediation_category(&category_raw),
            description: row.try_get("description")?,
            suggested_action: row.try_get("suggested_action")?,
            confidence: row.try_get::<i16, _>("confidence")?.clamp(0, 100) as u8,
            impact_estimate: row.try_get("impact_estimate")?,
            safety_level: parse_safety_level(&safety_raw),
            created_at: row.try_get("created_at")?,
            applied_at: row.try_get("applied_at")?,
            applied_by: row.try_get("applied_by")?,
            outcome: outcome_raw.as_deref().map(parse_outcome),
        });
    }

    Ok(recommendations)
}

async fn persist_recommendation(
    pool: &PgPool,
    recommendation: &RemediationRecommendation,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        INSERT INTO recommendations (
            id, alert_id, category, description, suggested_action, confidence,
            impact_estimate, safety_level, created_at, applied_at, applied_by, outcome
        )
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
        ON CONFLICT (id) DO UPDATE SET
            description = EXCLUDED.description,
            suggested_action = EXCLUDED.suggested_action,
            confidence = EXCLUDED.confidence,
            impact_estimate = EXCLUDED.impact_estimate,
            safety_level = EXCLUDED.safety_level,
            applied_at = EXCLUDED.applied_at,
            applied_by = EXCLUDED.applied_by,
            outcome = EXCLUDED.outcome
        "#,
    )
    .bind(recommendation.id)
    .bind(recommendation.alert_id)
    .bind(remediation_category_to_db(recommendation.category))
    .bind(&recommendation.description)
    .bind(&recommendation.suggested_action)
    .bind(recommendation.confidence as i16)
    .bind(&recommendation.impact_estimate)
    .bind(safety_level_to_db(recommendation.safety_level))
    .bind(recommendation.created_at)
    .bind(recommendation.applied_at)
    .bind(&recommendation.applied_by)
    .bind(recommendation.outcome.as_ref().map(outcome_to_db))
    .execute(pool)
    .await?;

    Ok(())
}

async fn list_recommendations(State(state): State<AppState>) -> impl IntoResponse {
    let mut recommendations = state.recommendation_engine.list();
    recommendations.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Json(recommendations)
}

async fn apply_recommendation(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(payload): Json<ApplyRecommendationRequest>,
) -> impl IntoResponse {
    match state.recommendation_engine.apply_safe(id, payload.applied_by) {
        Ok(recommendation) => {
            if let Err(err) = persist_recommendation(&state.db_pool, &recommendation).await {
                error!("failed persisting recommendation apply: {}", err);
                return (StatusCode::INTERNAL_SERVER_ERROR, "failed to apply recommendation").into_response();
            }
            let _ = state.broadcast_tx.send(WsMessage::RecommendationApplied {
                recommendation_id: id,
                result: "applied".to_string(),
            });
            (StatusCode::OK, Json(recommendation)).into_response()
        }
        Err("recommendation not found") => {
            (StatusCode::NOT_FOUND, "recommendation not found").into_response()
        }
        Err(_) => (
            StatusCode::FORBIDDEN,
            "only Safe recommendations can be auto-applied",
        )
            .into_response(),
    }
}

async fn dismiss_recommendation(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> impl IntoResponse {
    match state.recommendation_engine.dismiss(id) {
        Ok(recommendation) => {
            if let Err(err) = persist_recommendation(&state.db_pool, &recommendation).await {
                error!("failed persisting recommendation dismiss: {}", err);
                return (StatusCode::INTERNAL_SERVER_ERROR, "failed to dismiss recommendation").into_response();
            }
            let _ = state.broadcast_tx.send(WsMessage::RecommendationApplied {
                recommendation_id: id,
                result: "dismissed".to_string(),
            });
            (StatusCode::OK, Json(recommendation)).into_response()
        }
        Err(_) => (StatusCode::NOT_FOUND, "recommendation not found").into_response(),
    }
}

async fn recommendation_stats(State(state): State<AppState>) -> impl IntoResponse {
    let (total, applied, success) = state.recommendation_engine.stats();
    let accuracy = if applied > 0 {
        (success as f64 / applied as f64) * 100.0
    } else {
        0.0
    };
    Json(serde_json::json!({
        "total": total,
        "applied": applied,
        "success": success,
        "accuracy_percent": accuracy
    }))
}

fn maybe_update_cost_overlay(state: &AppState) {
    let wal = state.latest_wal.lock().unwrap().clone();
    let Some(wal) = wal else {
        return;
    };

    let bloat = state.latest_bloat.lock().unwrap().clone();
    let queries = state.latest_queries.lock().unwrap().clone();
    let cfg = state.cost_engine.config();
    let overlay = compute_cost_overlay(&cfg, &wal, &bloat, &queries, 30);
    state.cost_engine.update_overlay(overlay.clone());
    let _ = state.broadcast_tx.send(WsMessage::CostOverlayUpdate(overlay));
}

fn compute_cost_overlay(
    cfg: &CostConfig,
    wal: &WalMetrics,
    bloat: &[TableBloatInfo],
    queries: &[ActiveQuery],
    horizon_days: u32,
) -> CostOverlay {
    let active_queries = queries
        .iter()
        .filter(|q| matches!(q.state, QueryState::Active | QueryState::Blocked))
        .count() as f64;
    let cpu_util = (active_queries / (cfg.vcpu * 2.5)).clamp(0.0, 1.5);
    let memory_util = ((queries.len() as f64 * 0.08) / cfg.memory_gb).clamp(0.0, 1.3);

    let seq_scan_load: f64 = bloat.iter().map(|table| table.seq_scans as f64).sum::<f64>() / 1000.0;
    let iops_est = (wal.bytes_per_second.max(0) as f64 / 16384.0) + seq_scan_load;
    let iops_util = (iops_est / cfg.iops_baseline).clamp(0.0, 1.8);

    let total_bytes: f64 = bloat.iter().map(|table| table.total_bytes.max(0) as f64).sum();
    let bloat_bytes: f64 = bloat
        .iter()
        .map(|table| (table.total_bytes.max(0) as f64) * table.bloat_ratio.clamp(0.0, 1.0))
        .sum();
    let total_storage_gb = total_bytes / (1024.0 * 1024.0 * 1024.0);
    let storage_util = (total_storage_gb / 2000.0).clamp(0.0, 1.5);

    let network_util = ((wal.bytes_per_second.max(0) as f64) / (80.0 * 1024.0 * 1024.0)).clamp(0.0, 1.0);

    let pressures = vec![
        pressure(ResourceType::Cpu, cpu_util),
        pressure(ResourceType::Memory, memory_util),
        pressure(ResourceType::Iops, iops_util),
        pressure(ResourceType::Storage, storage_util),
        pressure(ResourceType::Network, network_util),
    ];

    let bloat_gb = bloat_bytes / (1024.0 * 1024.0 * 1024.0);
    let wasted_storage_cost = bloat_gb * cfg.storage_cost_per_gb;
    let iops_surcharge = ((iops_util - 1.0).max(0.0)) * 140.0;
    let estimated_monthly_spend = cfg.base_monthly_cost + (total_storage_gb * cfg.storage_cost_per_gb) + iops_surcharge;

    let daily_growth_gb = ((wal.bytes_per_second.max(0) as f64) * 86400.0 * 0.10)
        / (1024.0 * 1024.0 * 1024.0);
    let projected_storage_gb = total_storage_gb + (daily_growth_gb * horizon_days as f64);
    let projected_iops_peak = (iops_est * 1.3).round().max(0.0) as u32;
    let recommended_instance_tier = recommend_instance_tier(cfg, cpu_util, iops_util, storage_util);

    let target_base = match recommended_instance_tier.as_str() {
        "db.r6g.2xlarge" => 1694.0,
        "db.r6g.4xlarge" => 3388.0,
        _ => cfg.base_monthly_cost,
    };

    CostOverlay {
        timestamp: chrono::Utc::now(),
        instance_id: cfg.instance_id.clone(),
        resource_pressures: pressures,
        estimated_monthly_spend: (estimated_monthly_spend + wasted_storage_cost).max(0.0),
        currency: cfg.currency.clone(),
        projection: Some(CapacityProjection {
            horizon_days,
            projected_storage_gb,
            projected_iops_peak,
            recommended_instance_tier,
            estimated_cost_delta: (target_base - cfg.base_monthly_cost).max(0.0),
        }),
    }
}

fn pressure(resource: ResourceType, utilization: f64) -> ResourcePressure {
    let bounded = utilization.clamp(0.0, 1.5);
    let level = if bounded >= 0.90 {
        PressureLevel::Critical
    } else if bounded >= 0.75 {
        PressureLevel::High
    } else if bounded >= 0.45 {
        PressureLevel::Moderate
    } else {
        PressureLevel::Low
    };

    ResourcePressure {
        resource,
        current_utilization: bounded,
        headroom_percent: ((1.0 - bounded).max(0.0)) * 100.0,
        pressure_level: level,
    }
}

fn recommend_instance_tier(cfg: &CostConfig, cpu_util: f64, iops_util: f64, storage_util: f64) -> String {
    if cpu_util > 1.0 || iops_util > 1.0 || storage_util > 1.0 {
        return "db.r6g.4xlarge".to_string();
    }
    if cpu_util > 0.8 || iops_util > 0.8 || storage_util > 0.8 {
        return "db.r6g.2xlarge".to_string();
    }
    cfg.instance_id.clone()
}

async fn get_cost_overlay(State(state): State<AppState>) -> impl IntoResponse {
    if let Some(overlay) = state.cost_engine.latest_overlay() {
        return (StatusCode::OK, Json(overlay)).into_response();
    }

    let wal = state.latest_wal.lock().unwrap().clone();
    let Some(wal) = wal else {
        return (StatusCode::NOT_FOUND, "cost overlay not available yet").into_response();
    };

    let bloat = state.latest_bloat.lock().unwrap().clone();
    let queries = state.latest_queries.lock().unwrap().clone();
    let cfg = state.cost_engine.config();
    let overlay = compute_cost_overlay(&cfg, &wal, &bloat, &queries, 30);
    state.cost_engine.update_overlay(overlay.clone());
    (StatusCode::OK, Json(overlay)).into_response()
}

async fn get_cost_projection(
    State(state): State<AppState>,
    Query(query): Query<ProjectionQuery>,
) -> impl IntoResponse {
    let horizon_days = query.horizon_days.unwrap_or(30).max(1);

    if let Some(projection) = state.cost_engine.projection(horizon_days) {
        return (StatusCode::OK, Json(projection)).into_response();
    }

    let wal = state.latest_wal.lock().unwrap().clone();
    let Some(wal) = wal else {
        return (StatusCode::NOT_FOUND, "projection not available yet").into_response();
    };
    let bloat = state.latest_bloat.lock().unwrap().clone();
    let queries = state.latest_queries.lock().unwrap().clone();
    let cfg = state.cost_engine.config();
    let overlay = compute_cost_overlay(&cfg, &wal, &bloat, &queries, horizon_days);
    let projection = overlay.projection.clone().unwrap();
    state.cost_engine.update_overlay(overlay);
    (StatusCode::OK, Json(projection)).into_response()
}

async fn get_cost_pricing(State(state): State<AppState>) -> impl IntoResponse {
    Json(state.cost_engine.pricing_sheet())
}

async fn configure_cost(
    State(state): State<AppState>,
    Json(payload): Json<ConfigureCostRequest>,
) -> impl IntoResponse {
    let config = state.cost_engine.update_config(payload);
    (StatusCode::OK, Json(config))
}

fn metric_source_to_db(source: MetricSource) -> &'static str {
    match source {
        MetricSource::WalMetrics => "wal_metrics",
        MetricSource::TableBloat => "table_bloat",
        MetricSource::QueryStream => "query_stream",
    }
}

fn parse_metric_source(source: &str) -> MetricSource {
    match source {
        "wal_metrics" => MetricSource::WalMetrics,
        "table_bloat" => MetricSource::TableBloat,
        "query_stream" => MetricSource::QueryStream,
        _ => MetricSource::WalMetrics,
    }
}

fn severity_to_db(severity: Severity) -> &'static str {
    match severity {
        Severity::Info => "info",
        Severity::Warning => "warning",
        Severity::Critical => "critical",
    }
}

fn parse_severity(raw: &str) -> Severity {
    match raw {
        "info" => Severity::Info,
        "warning" => Severity::Warning,
        "critical" => Severity::Critical,
        _ => Severity::Warning,
    }
}

fn remediation_category_to_db(category: RemediationCategory) -> &'static str {
    match category {
        RemediationCategory::VacuumBloat => "vacuum_bloat",
        RemediationCategory::AddIndex => "add_index",
        RemediationCategory::DropUnusedIndex => "drop_unused_index",
        RemediationCategory::TuneCheckpoint => "tune_checkpoint",
        RemediationCategory::KillLongQuery => "kill_long_query",
        RemediationCategory::RewriteQuery => "rewrite_query",
        RemediationCategory::ScaleStorage => "scale_storage",
    }
}

fn parse_remediation_category(raw: &str) -> RemediationCategory {
    match raw {
        "vacuum_bloat" => RemediationCategory::VacuumBloat,
        "add_index" => RemediationCategory::AddIndex,
        "drop_unused_index" => RemediationCategory::DropUnusedIndex,
        "tune_checkpoint" => RemediationCategory::TuneCheckpoint,
        "kill_long_query" => RemediationCategory::KillLongQuery,
        "rewrite_query" => RemediationCategory::RewriteQuery,
        "scale_storage" => RemediationCategory::ScaleStorage,
        _ => RemediationCategory::RewriteQuery,
    }
}

fn safety_level_to_db(level: SafetyLevel) -> &'static str {
    match level {
        SafetyLevel::Safe => "safe",
        SafetyLevel::Caution => "caution",
        SafetyLevel::Danger => "danger",
    }
}

fn parse_safety_level(raw: &str) -> SafetyLevel {
    match raw {
        "safe" => SafetyLevel::Safe,
        "caution" => SafetyLevel::Caution,
        "danger" => SafetyLevel::Danger,
        _ => SafetyLevel::Caution,
    }
}

fn outcome_to_db(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Success => "success",
        Outcome::Failure => "failure",
        Outcome::NoChange => "no_change",
        Outcome::Dismissed => "dismissed",
    }
}

fn parse_outcome(raw: &str) -> Outcome {
    match raw {
        "success" => Outcome::Success,
        "failure" => Outcome::Failure,
        "no_change" => Outcome::NoChange,
        "dismissed" => Outcome::Dismissed,
        _ => Outcome::NoChange,
    }
}

fn default_alert_rules() -> Vec<AlertRule> {
    vec![
        AlertRule {
            id: Uuid::new_v4(),
            name: "High WAL Throughput".to_string(),
            metric_source: MetricSource::WalMetrics,
            condition: Condition::Threshold(ThresholdCondition {
                metric: "wal.bytes_per_second".to_string(),
                op: ComparisonOp::GreaterThan,
                value: 5_000_000.0,
            }),
            severity: Severity::Warning,
            cooldown_secs: 30,
            enabled: true,
        },
        AlertRule {
            id: Uuid::new_v4(),
            name: "Critical Table Bloat".to_string(),
            metric_source: MetricSource::TableBloat,
            condition: Condition::Threshold(ThresholdCondition {
                metric: "table.bloat_ratio".to_string(),
                op: ComparisonOp::GreaterThan,
                value: 0.30,
            }),
            severity: Severity::Critical,
            cooldown_secs: 120,
            enabled: true,
        },
        AlertRule {
            id: Uuid::new_v4(),
            name: "Long Running Query".to_string(),
            metric_source: MetricSource::QueryStream,
            condition: Condition::Threshold(ThresholdCondition {
                metric: "query.duration_ms".to_string(),
                op: ComparisonOp::GreaterThan,
                value: 10_000.0,
            }),
            severity: Severity::Warning,
            cooldown_secs: 15,
            enabled: true,
        },
    ]
}
