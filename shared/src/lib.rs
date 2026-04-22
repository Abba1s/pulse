use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// WebSocket message types for real-time communication
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", content = "payload")]
pub enum WsMessage {
    /// WAL (Write Ahead Log) metrics update
    WalMetrics(WalMetrics),
    /// Table bloat heatmap data
    TableBloat(Vec<TableBloatInfo>),
    /// Active query stream
    QueryStream(Vec<ActiveQuery>),
    /// Initial connection handshake
    Connected(ConnectionInfo),
    /// Error message
    Error(String),
    /// Heartbeat ping/pong
    Ping,
    Pong,
}

/// WAL metrics with delta calculation
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct WalMetrics {
    pub timestamp: DateTime<Utc>,
    /// Current WAL LSN position
    pub current_lsn: String,
    /// WAL LSN as numeric for calculations
    pub lsn_numeric: i64,
    /// Bytes written since last measurement
    pub bytes_per_second: i64,
    /// Transaction rate (commits per second)
    pub xact_per_second: f64,
    /// Checkpoint in progress
    pub checkpoint_in_progress: bool,
    /// Seconds since last checkpoint
    pub seconds_since_checkpoint: i64,
    /// Historical data points for charting (last 60 seconds)
    pub history: Vec<WalDataPoint>,
}

/// Single data point for WAL chart
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct WalDataPoint {
    pub timestamp: DateTime<Utc>,
    pub bytes_per_second: i64,
    pub xact_rate: f64,
}

/// Table bloat information
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TableBloatInfo {
    pub schema: String,
    pub table_name: String,
    /// Estimated live tuples
    pub live_tuples: i64,
    /// Estimated dead tuples (bloat)
    pub dead_tuples: i64,
    /// Bloat ratio (dead / (live + dead))
    pub bloat_ratio: f64,
    /// Table size in bytes
    pub total_bytes: i64,
    /// Human-readable size
    pub size_pretty: String,
    /// Last vacuum time
    pub last_vacuum: Option<DateTime<Utc>>,
    /// Last autovacuum time
    pub last_autovacuum: Option<DateTime<Utc>>,
    /// Sequential scans count
    pub seq_scans: i64,
    /// Index scans count
    pub idx_scans: i64,
    /// Hot update ratio
    pub hot_update_ratio: f64,
}

impl TableBloatInfo {
    /// Get severity level based on bloat ratio
    pub fn severity(&self) -> BloatSeverity {
        match self.bloat_ratio {
            r if r >= 0.5 => BloatSeverity::Critical,
            r if r >= 0.3 => BloatSeverity::High,
            r if r >= 0.15 => BloatSeverity::Medium,
            r if r >= 0.05 => BloatSeverity::Low,
            _ => BloatSeverity::Healthy,
        }
    }

    /// Get color hex based on severity
    pub fn color_hex(&self) -> &'static str {
        match self.severity() {
            BloatSeverity::Critical => "#ff0040",
            BloatSeverity::High => "#ff6600",
            BloatSeverity::Medium => "#ffcc00",
            BloatSeverity::Low => "#88ff00",
            BloatSeverity::Healthy => "#00ff88",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum BloatSeverity {
    Healthy,
    Low,
    Medium,
    High,
    Critical,
}

/// Active query from pg_stat_activity
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ActiveQuery {
    pub pid: i32,
    pub query_id: Option<Uuid>,
    pub usename: Option<String>,
    pub application_name: Option<String>,
    pub client_addr: Option<String>,
    pub backend_start: Option<DateTime<Utc>>,
    pub xact_start: Option<DateTime<Utc>>,
    pub query_start: Option<DateTime<Utc>>,
    pub state: QueryState,
    pub query: Option<String>,
    pub wait_event_type: Option<String>,
    pub wait_event: Option<String>,
}

impl ActiveQuery {
    /// Calculate query duration in milliseconds
    pub fn duration_ms(&self) -> i64 {
        self.query_start
            .map(|start| Utc::now().signed_duration_since(start).num_milliseconds())
            .unwrap_or(0)
    }

    /// Get execution phase color
    pub fn phase_color(&self) -> &'static str {
        let duration = self.duration_ms();
        match self.state {
            QueryState::Active => match duration {
                d if d > 30000 => "#ff0040",  // > 30s: Critical red
                d if d > 10000 => "#ff6600",  // > 10s: Warning orange
                d if d > 3000 => "#ffcc00",   // > 3s: Caution yellow
                _ => "#00ff88",               // Fast: Healthy green
            },
            QueryState::IdleInTransaction => "#ff00ff", // Magenta for idle in transaction
            QueryState::Blocked => "#ff0040",           // Red for blocked
            _ => "#888888",                             // Gray for others
        }
    }

    /// Check if query is long-running
    pub fn is_long_running(&self) -> bool {
        self.duration_ms() > 10000 && matches!(self.state, QueryState::Active)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum QueryState {
    Active,
    Idle,
    IdleInTransaction,
    IdleInTransactionAborted,
    FastpathFunctionCall,
    Disabled,
    Blocked,
    Unknown,
}

/// Connection information sent on WebSocket connect
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConnectionInfo {
    pub server_version: String,
    pub server_time: DateTime<Utc>,
    pub database_name: String,
    pub update_interval_ms: u64,
}

/// Dashboard configuration
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DashboardConfig {
    pub wal_history_seconds: usize,
    pub max_queries_displayed: usize,
    pub bloat_refresh_seconds: u64,
    pub query_refresh_milliseconds: u64,
}

impl Default for DashboardConfig {
    fn default() -> Self {
        Self {
            wal_history_seconds: 60,
            max_queries_displayed: 50,
            bloat_refresh_seconds: 10,
            query_refresh_milliseconds: 500,
        }
    }
}
