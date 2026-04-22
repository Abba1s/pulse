use dioxus::prelude::*;
use gloo_timers::future::TimeoutFuture;
use pulse_shared::{
    ActiveQuery, ConnectionInfo, TableBloatInfo, WalMetrics, WsMessage,
};
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::prelude::*;
use web_sys::{console, WebSocket};

mod components;
use components::{query_stream::QueryStream, table_bloat::TableBloatHeatmap, wal_heartbeat::WalHeartbeat};

/// Global application state
#[derive(Clone, Debug, Default)]
struct AppState {
    connected: bool,
    connection_info: Option<ConnectionInfo>,
    wal_metrics: Option<WalMetrics>,
    table_bloat: Vec<TableBloatInfo>,
    queries: Vec<ActiveQuery>,
    error: Option<String>,
}

#[derive(Clone, Debug)]
enum UiEvent {
    Connected,
    Disconnected,
    ConnectionError(String),
    WsMessage(WsMessage),
}

/// WebSocket URL - uses current host
const WS_URL: &str = if option_env!("WS_URL").is_some() {
    option_env!("WS_URL").unwrap()
} else {
    "ws://localhost:8080/ws"
};

#[wasm_bindgen(start)]
pub fn main() {
    wasm_logger::init(wasm_logger::Config::default());
    console::log_1(&"Pulse PostgreSQL Visualizer starting...".into());
    dioxus_web::launch::launch_cfg(app, dioxus_web::Config::new());
}

fn app() -> Element {
    let state = use_signal(|| AppState::default());
    let mut ws = use_signal(|| None as Option<WebSocket>);
    let event_queue = use_hook(|| Rc::new(RefCell::new(Vec::<UiEvent>::new())));

    // Process browser callback events inside Dioxus runtime.
    let queue_for_runtime = event_queue.clone();
    let mut state_for_runtime = state;
    use_future(move || {
        let queue_for_runtime = queue_for_runtime.clone();
        async move {
            loop {
                let events = {
                    let mut queue = queue_for_runtime.borrow_mut();
                    if queue.is_empty() {
                        Vec::new()
                    } else {
                        queue.drain(..).collect::<Vec<_>>()
                    }
                };

                for event in events {
                    handle_ui_event(event, &mut state_for_runtime);
                }

                TimeoutFuture::new(16).await;
            }
        }
    });

    // WebSocket connection effect
    use_effect(move || {
        if ws().is_some() {
            return;
        }

        // let window = web_sys::window().expect("no window");
        // let location = window.location();
        // let protocol = location.protocol().unwrap_or_else(|_| "http:".to_string());
        // let hostname = location.hostname().unwrap_or_else(|_| "localhost".to_string());
        // let port = location.port().unwrap_or_else(|_| "8080".to_string());
        
        // let ws_protocol = if protocol == "https:" { "wss" } else { "ws" };
        let ws_url = WS_URL.to_string();
        
        console::log_1(&format!("Connecting to WebSocket: {}", ws_url).into());
        
        let websocket = WebSocket::new(&ws_url).expect("Failed to create WebSocket");

        // On open
        let queue = event_queue.clone();
        let onopen = Closure::wrap(Box::new(move || {
            console::log_1(&"WebSocket connected".into());
            queue.borrow_mut().push(UiEvent::Connected);
        }) as Box<dyn FnMut()>);
        websocket.set_onopen(Some(onopen.as_ref().unchecked_ref()));
        onopen.forget();
        
        // On message
        let queue = event_queue.clone();
        let onmessage = Closure::wrap(Box::new(move |e: web_sys::MessageEvent| {
            if let Ok(text) = e.data().dyn_into::<js_sys::JsString>() {
                let text_str = text.as_string().unwrap_or_default();
                if let Ok(msg) = serde_json::from_str::<WsMessage>(&text_str) {
                    queue.borrow_mut().push(UiEvent::WsMessage(msg));
                }
            }
        }) as Box<dyn FnMut(_)>);
        websocket.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));
        onmessage.forget();
        
        // On error
        let queue = event_queue.clone();
        let onerror = Closure::wrap(Box::new(move |e: web_sys::ErrorEvent| {
            console::error_1(&format!("WebSocket error: {:?}", e).into());
            queue
                .borrow_mut()
                .push(UiEvent::ConnectionError("Connection error".to_string()));
        }) as Box<dyn FnMut(_)>);
        websocket.set_onerror(Some(onerror.as_ref().unchecked_ref()));
        onerror.forget();
        
        // On close
        let queue = event_queue.clone();
        let onclose = Closure::wrap(Box::new(move |_e: web_sys::CloseEvent| {
            console::log_1(&"WebSocket closed".into());
            queue.borrow_mut().push(UiEvent::Disconnected);
        }) as Box<dyn FnMut(_)>);
        websocket.set_onclose(Some(onclose.as_ref().unchecked_ref()));
        onclose.forget();
        
        ws.set(Some(websocket));
    });

    let current_state = state();
    let indicator_color = if current_state.connected {
        "#00ff88"
    } else {
        "#ff0040"
    };
    let indicator_style = format!(
        "width: 12px; height: 12px; border-radius: 50%; background: {color}; box-shadow: 0 0 10px {color}; transition: all 0.3s ease;",
        color = indicator_color,
    );

    let connection_status = current_state.connection_info.as_ref().map(|info| {
        let server_version = info.server_version.split(' ').next().unwrap_or("");
        let server_time = info.server_time.format("%Y-%m-%d %H:%M:%S UTC").to_string();
        (format!("{} @ {}", info.database_name, server_version), server_time)
    });
    
    rsx! {
        div {
            class: "pulse-container",
            style: "background: #0a0a0f; min-height: 100vh; color: #e0e0e0; font-family: 'JetBrains Mono', monospace;",
            
            // Header
            header {
                class: "pulse-header",
                style: "padding: 1rem 2rem; border-bottom: 1px solid #1a1a2e; display: flex; justify-content: space-between; align-items: center; background: linear-gradient(90deg, #0a0a0f 0%, #1a1a2e 100%);",
                
                div {
                    class: "logo",
                    style: "display: flex; align-items: center; gap: 0.75rem;",
                    
                    // Pulse indicator
                    div {
                        class: if current_state.connected { "pulse-indicator active" } else { "pulse-indicator" },
                        style: indicator_style,
                    }
                    
                    h1 {
                        style: "margin: 0; font-size: 1.5rem; font-weight: 700; background: linear-gradient(90deg, #00ff88, #00ccff); -webkit-background-clip: text; -webkit-text-fill-color: transparent;",
                        "PULSE"
                    }
                }
                
                div {
                    class: "connection-info",
                    style: "font-size: 0.75rem; color: #888; text-align: right;",
                    
                    if let Some((connection_label, server_time)) = connection_status {
                        div { "{connection_label}" }
                        div { "{server_time}" }
                    } else {
                        div { "Connecting..." }
                    }
                }
            }
            
            // Main dashboard grid
            main {
                class: "dashboard-grid",
                style: "padding: 1.5rem; display: grid; grid-template-columns: 1fr 1fr; grid-template-rows: auto auto; gap: 1.5rem; max-width: 1920px; margin: 0 auto;",
                
                // WAL Heartbeat - spans full width on top
                section {
                    class: "wal-section",
                    style: "grid-column: 1 / -1; background: #111118; border-radius: 12px; border: 1px solid #1a1a2e; overflow: hidden;",
                    
                    div {
                        class: "section-header",
                        style: "padding: 1rem 1.5rem; border-bottom: 1px solid #1a1a2e; display: flex; justify-content: space-between; align-items: center;",
                        
                        h2 {
                            style: "margin: 0; font-size: 0.875rem; font-weight: 600; color: #00ff88; text-transform: uppercase; letter-spacing: 0.1em;",
                            "WAL Heartbeat"
                        }
                        
                        if let Some(ref metrics) = current_state.wal_metrics {
                            div {
                                class: "metrics-badges",
                                style: "display: flex; gap: 1rem; font-size: 0.75rem;",
                                
                                span {
                                    style: "color: #00ccff;",
                                    "{format_bytes(metrics.bytes_per_second)}/s"
                                }
                                span {
                                    style: "color: #ffcc00;",
                                    "{metrics.xact_per_second:.1} xact/s"
                                }
                                if metrics.checkpoint_in_progress {
                                    span {
                                        style: "color: #ff0040; animation: blink 0.5s infinite;",
                                        "CHECKPOINT"
                                    }
                                }
                            }
                        }
                    }
                    
                    WalHeartbeat {
                        metrics: current_state.wal_metrics.clone(),
                    }
                }
                
                // Table Bloat Heatmap
                section {
                    class: "bloat-section",
                    style: "background: #111118; border-radius: 12px; border: 1px solid #1a1a2e; overflow: hidden; display: flex; flex-direction: column;",
                    
                    div {
                        class: "section-header",
                        style: "padding: 1rem 1.5rem; border-bottom: 1px solid #1a1a2e; display: flex; justify-content: space-between; align-items: center;",
                        
                        h2 {
                            style: "margin: 0; font-size: 0.875rem; font-weight: 600; color: #ff6600; text-transform: uppercase; letter-spacing: 0.1em;",
                            "Table Bloat Heatmap"
                        }
                        
                        div {
                            class: "legend",
                            style: "display: flex; gap: 0.5rem; align-items: center; font-size: 0.625rem;",
                            
                            span { style: "color: #00ff88;", "Healthy" }
                            span { style: "color: #88ff00;", "Low" }
                            span { style: "color: #ffcc00;", "Medium" }
                            span { style: "color: #ff6600;", "High" }
                            span { style: "color: #ff0040;", "Critical" }
                        }
                    }
                    
                    div {
                        class: "section-content",
                        style: "flex: 1; padding: 1rem;",
                        
                        TableBloatHeatmap {
                            tables: current_state.table_bloat.clone(),
                        }
                    }
                }
                
                // Query Stream
                section {
                    class: "query-section",
                    style: "background: #111118; border-radius: 12px; border: 1px solid #1a1a2e; overflow: hidden; display: flex; flex-direction: column;",
                    
                    div {
                        class: "section-header",
                        style: "padding: 1rem 1.5rem; border-bottom: 1px solid #1a1a2e; display: flex; justify-content: space-between; align-items: center;",
                        
                        h2 {
                            style: "margin: 0; font-size: 0.875rem; font-weight: 600; color: #00ccff; text-transform: uppercase; letter-spacing: 0.1em;",
                            "Query Stream"
                        }
                        
                        div {
                            class: "query-count",
                            style: "font-size: 0.75rem; color: #888;",
                            "{current_state.queries.len()} active"
                        }
                    }
                    
                    div {
                        class: "section-content",
                        style: "flex: 1; padding: 0; overflow: hidden;",
                        
                        QueryStream {
                            queries: current_state.queries.clone(),
                        }
                    }
                }
            }
        }
        
        style { {include_str!("styles.css")} }
    }
}

/// Apply browser callback events to app state from within Dioxus runtime.
fn handle_ui_event(event: UiEvent, state: &mut Signal<AppState>) {
    match event {
        UiEvent::Connected => {
            let mut current = state.write();
            current.connected = true;
            current.error = None;
        }
        UiEvent::Disconnected => {
            let mut current = state.write();
            current.connected = false;
        }
        UiEvent::ConnectionError(err) => {
            let mut current = state.write();
            current.connected = false;
            current.error = Some(err);
        }
        UiEvent::WsMessage(msg) => handle_ws_message(msg, state),
    }
}

/// Handle incoming WebSocket messages
fn handle_ws_message(msg: WsMessage, state: &mut Signal<AppState>) {
    let mut current = state.write();
    
    match msg {
        WsMessage::Connected(info) => {
            current.connection_info = Some(info);
            current.connected = true;
            current.error = None;
        }
        WsMessage::WalMetrics(metrics) => {
            current.wal_metrics = Some(metrics);
        }
        WsMessage::TableBloat(tables) => {
            current.table_bloat = tables;
        }
        WsMessage::QueryStream(queries) => {
            current.queries = queries;
        }
        WsMessage::Error(err) => {
            current.error = Some(err);
        }
        _ => {}
    }
    
}

/// Format bytes to human-readable string
fn format_bytes(bytes: i64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    let mut size = bytes as f64;
    let mut unit_idx = 0;
    
    while size >= 1024.0 && unit_idx < UNITS.len() - 1 {
        size /= 1024.0;
        unit_idx += 1;
    }
    
    format!("{:.1} {}", size, UNITS[unit_idx])
}
