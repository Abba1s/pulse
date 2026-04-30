use dioxus::prelude::*;
use gloo_timers::future::TimeoutFuture;
use pulse_shared::{
    ActiveQuery, AlertEvent, ConnectionInfo, CostOverlay, Outcome,
    RemediationRecommendation, ResourceType, TableBloatInfo, WalMetrics, WsMessage,
};
use reqwasm::http::Request;
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use web_sys::{console, WebSocket};

mod components;
use components::{
    alert_panel::AlertPanel,
    cost_overlay::{pressure_for_resource, CostOverlayPanel},
    query_stream::QueryStream,
    recommendation_panel::RecommendationPanel,
    table_bloat::TableBloatHeatmap,
    wal_heartbeat::WalHeartbeat,
};

/// Global application state
#[derive(Clone, Debug, Default)]
struct AppState {
    connected: bool,
    connection_info: Option<ConnectionInfo>,
    wal_metrics: Option<WalMetrics>,
    table_bloat: Vec<TableBloatInfo>,
    queries: Vec<ActiveQuery>,
    alerts: Vec<AlertEvent>,
    recommendations: Vec<RemediationRecommendation>,
    cost_overlay: Option<CostOverlay>,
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

const API_URL: &str = if option_env!("API_URL").is_some() {
    option_env!("API_URL").unwrap()
} else {
    "http://localhost:8080"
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
    let mut theme = use_signal(|| "dark".to_string());
    let event_queue = use_hook(|| Rc::new(RefCell::new(Vec::<UiEvent>::new())));

    // Initialize theme on mount and set it in DOM
    use_effect(move || {
        if let Some(window) = web_sys::window() {
            if let Some(document) = window.document() {
                let _ = document.document_element()
                    .unwrap()
                    .set_attribute("data-theme", &theme());
            }
        }
    });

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

    let ws_for_actions = ws;
    let send_ws_message = move |msg: WsMessage| {
        if let Some(socket) = ws_for_actions() {
            if let Ok(json) = serde_json::to_string(&msg) {
                let _ = socket.send_with_str(&json);
            }
        }
    };

    let state_for_apply = state;
    let apply_recommendation = move |id: uuid::Uuid| {
        let mut state_for_apply = state_for_apply;
        spawn_local(async move {
            let url = format!("{}/api/recommendations/{}/apply", API_URL, id);
            let response = Request::post(&url)
                .header("content-type", "application/json")
                .body("{\"applied_by\":\"frontend\"}")
                .send()
                .await;

            match response {
                Ok(resp) if resp.ok() => {
                    if let Ok(updated) = resp.json::<RemediationRecommendation>().await {
                        let mut current = state_for_apply.write();
                        if let Some(rec) = current
                            .recommendations
                            .iter_mut()
                            .find(|rec| rec.id == updated.id)
                        {
                            *rec = updated;
                        }
                    }
                }
                _ => {
                    let mut current = state_for_apply.write();
                    current.error = Some("Failed to apply recommendation".to_string());
                }
            }
        });
    };

    let state_for_dismiss = state;
    let dismiss_recommendation = move |id: uuid::Uuid| {
        let mut state_for_dismiss = state_for_dismiss;
        spawn_local(async move {
            let url = format!("{}/api/recommendations/{}/dismiss", API_URL, id);
            let response = Request::post(&url).send().await;

            match response {
                Ok(resp) if resp.ok() => {
                    if let Ok(updated) = resp.json::<RemediationRecommendation>().await {
                        let mut current = state_for_dismiss.write();
                        if let Some(rec) = current
                            .recommendations
                            .iter_mut()
                            .find(|rec| rec.id == updated.id)
                        {
                            *rec = updated;
                        }
                    }
                }
                _ => {
                    let mut current = state_for_dismiss.write();
                    current.error = Some("Failed to dismiss recommendation".to_string());
                }
            }
        });
    };

    let mut state_for_overlay_fetch = state;
    use_future(move || async move {
        let url = format!("{}/api/cost/overlay", API_URL);
        if let Ok(response) = Request::get(&url).send().await {
            if response.ok() {
                if let Ok(overlay) = response.json::<CostOverlay>().await {
                    let mut current = state_for_overlay_fetch.write();
                    current.cost_overlay = Some(overlay);
                }
            }
        }
    });

    let current_state = state();
    let wal_iops_pct = pressure_for_resource(&current_state.cost_overlay, ResourceType::Iops)
        .map(|value| format!("IOPS {:.0}%", (value.clamp(0.0, 1.0) * 100.0)))
        .unwrap_or_else(|| "IOPS --".to_string());
    let bloat_storage_pct = pressure_for_resource(&current_state.cost_overlay, ResourceType::Storage)
        .map(|value| format!("Storage {:.0}%", (value.clamp(0.0, 1.0) * 100.0)))
        .unwrap_or_else(|| "Storage --".to_string());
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

    let toggle_theme = move |_| {
        let new_theme = if theme() == "dark" { "light" } else { "dark" };
        theme.set(new_theme.to_string());
        if let Some(window) = web_sys::window() {
            if let Some(document) = window.document() {
                let _ = document.document_element()
                    .unwrap()
                    .set_attribute("data-theme", new_theme);
            }
        }
    };
    
    rsx! {
        div {
            class: "pulse-container",
            style: "background: var(--color-bg-primary); min-height: 100vh; color: var(--color-text-primary); font-family: var(--font-mono); transition: background 0.3s ease, color 0.3s ease;",
            
            // Header
            header {
                class: "pulse-header",
                style: "padding: 1rem 2rem; border-bottom: 1px solid var(--color-border); display: flex; justify-content: space-between; align-items: center; background: linear-gradient(90deg, var(--color-bg-primary) 0%, var(--color-border) 100%);",
                
                div {
                    class: "logo",
                    style: "display: flex; align-items: center; gap: 0.75rem;",
                    
                    // Pulse indicator
                    div {
                        class: if current_state.connected { "pulse-indicator active" } else { "pulse-indicator" },
                        style: indicator_style,
                    }
                    
                    h1 {
                        style: "margin: 0; font-size: 1.5rem; font-weight: 700; background: linear-gradient(90deg, var(--color-accent-green), var(--color-accent-blue)); -webkit-background-clip: text; -webkit-text-fill-color: transparent; background-clip: text;",
                        "PULSE"
                    }
                }
                
                div {
                    style: "display: flex; align-items: center; gap: 2rem;",
                    
                    // Theme toggle button
                    button {
                        class: "theme-toggle",
                        onclick: toggle_theme,
                        
                        span {
                            class: "theme-icon",
                            if theme() == "dark" { "☀️" } else { "🌙" }
                        }
                        span {
                            if theme() == "dark" { "Light" } else { "Dark" }
                        }
                    }
                    
                    // Connection info
                    div {
                        class: "connection-info",
                        style: "font-size: 0.75rem; color: var(--color-text-secondary); text-align: right;",
                        
                        if let Some((connection_label, server_time)) = connection_status {
                            div { "{connection_label}" }
                            div { "{server_time}" }
                        } else {
                            div { "Connecting..." }
                        }
                    }
                }
            }
            
            // Main dashboard grid
            main {
                class: "dashboard-grid",
                style: "padding: 2rem; display: grid; grid-template-columns: repeat(auto-fit, minmax(500px, 1fr)); grid-auto-rows: auto; gap: 2rem; max-width: 2000px; margin: 0 auto; background: var(--color-bg-primary);",
                


                     // Alerts
                section {
                    class: "alerts-section",
                    style: "grid-column: 1 / -1; background: var(--color-bg-secondary); border-radius: 12px; border: 1px solid var(--color-border); overflow: hidden;",

                    div {
                        class: "section-header",
                        style: "padding: 1rem 1.5rem; border-bottom: 1px solid var(--color-border); display: flex; justify-content: space-between; align-items: center;",

                        h2 {
                            style: "margin: 0; font-size: 0.875rem; font-weight: 600; color: var(--color-accent-red); text-transform: uppercase; letter-spacing: 0.1em;",
                            "Actionable Alerts"
                        }

                        div {
                            style: "font-size: 0.75rem; color: var(--color-text-secondary);",
                            "{current_state.alerts.iter().filter(|a| a.resolved_at.is_none()).count()} active"
                        }
                    }

                    AlertPanel {
                        alerts: {
                            let mut alerts = current_state.alerts.clone();
                            alerts.sort_by(|a, b| b.fired_at.cmp(&a.fired_at));
                            alerts
                        },
                        on_ack: move |id| {
                            send_ws_message(WsMessage::AlertAcknowledged { alert_id: id });
                        },
                        on_resolve: move |id| {
                            send_ws_message(WsMessage::AlertResolved { alert_id: id });
                        },
                    }
                }

                // Table Bloat Heatmap
                section {
                    class: "bloat-section",
                    style: "background: var(--color-bg-secondary); border-radius: 12px; border: 1px solid var(--color-border); overflow: hidden; display: flex; flex-direction: column;",
                    
                    div {
                        class: "section-header",
                        style: "padding: 1rem 1.5rem; border-bottom: 1px solid var(--color-border); display: flex; justify-content: space-between; align-items: center;",
                        
                        h2 {
                            style: "margin: 0; font-size: 0.875rem; font-weight: 600; color: var(--color-accent-orange); text-transform: uppercase; letter-spacing: 0.1em;",
                            "Table Bloat Heatmap"
                        }
                        
                        div {
                            class: "legend",
                            style: "display: flex; gap: 0.5rem; align-items: center; font-size: 0.625rem;",
                            
                            span { style: "color: var(--color-accent-green);", "Healthy" }
                            span { style: "color: var(--color-accent-yellow);", "Low" }
                            span { style: "color: var(--color-accent-orange);", "Medium" }
                            span { style: "color: var(--color-accent-red);", "High" }
                            span { style: "color: var(--color-accent-magenta);", "Critical" }
                            span { style: "color: var(--color-accent-blue); margin-left: 0.4rem;", "{bloat_storage_pct}" }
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
                    style: "background: var(--color-bg-secondary); border-radius: 12px; border: 1px solid var(--color-border); overflow: hidden; display: flex; flex-direction: column;",
                    
                    div {
                        class: "section-header",
                        style: "padding: 1rem 1.5rem; border-bottom: 1px solid var(--color-border); display: flex; justify-content: space-between; align-items: center;",
                        
                        h2 {
                            style: "margin: 0; font-size: 0.875rem; font-weight: 600; color: var(--color-accent-blue); text-transform: uppercase; letter-spacing: 0.1em;",
                            "Query Stream"
                        }
                        
                        div {
                            class: "query-count",
                            style: "font-size: 0.75rem; color: var(--color-text-secondary);",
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

              

                                // Cost Awareness Overlay
                section {
                    class: "cost-section",
                    style: "grid-column: 1 / -1; background: var(--color-bg-secondary); border-radius: 12px; border: 1px solid var(--color-border); overflow: hidden;",

                    div {
                        class: "section-header",
                        style: "padding: 1rem 1.5rem; border-bottom: 1px solid var(--color-border); display: flex; justify-content: space-between; align-items: center;",

                        h2 {
                            style: "margin: 0; font-size: 0.875rem; font-weight: 600; color: var(--color-accent-blue); text-transform: uppercase; letter-spacing: 0.1em;",
                            "Cost Awareness Overlay"
                        }

                        div {
                            style: "font-size: 0.75rem; color: var(--color-text-secondary);",
                            if let Some(ref overlay) = current_state.cost_overlay {
                                "{overlay.instance_id}"
                            } else {
                                "warming up"
                            }
                        }
                    }

                    div {
                        style: "padding: 1rem;",
                        CostOverlayPanel {
                            overlay: current_state.cost_overlay.clone(),
                        }
                    }
                }

                // WAL Heartbeat - spans full width on top
                section {
                    class: "wal-section",
                    style: "grid-column: 1 / -1; background: var(--color-bg-secondary); border-radius: 12px; border: 1px solid var(--color-border); overflow: hidden;",
                    
                    div {
                        class: "section-header",
                        style: "padding: 1rem 1.5rem; border-bottom: 1px solid var(--color-border); display: flex; justify-content: space-between; align-items: center;",
                        
                        h2 {
                            style: "margin: 0; font-size: 0.875rem; font-weight: 600; color: var(--color-accent-green); text-transform: uppercase; letter-spacing: 0.1em;",
                            "WAL Heartbeat"
                        }
                        
                        if let Some(ref metrics) = current_state.wal_metrics {
                            div {
                                class: "metrics-badges",
                                style: "display: flex; gap: 1rem; font-size: 0.75rem;",
                                
                                span {
                                    style: "color: var(--color-accent-blue);",
                                    "{format_bytes(metrics.bytes_per_second)}/s"
                                }
                                span {
                                    style: "color: var(--color-accent-blue);",
                                    "{wal_iops_pct}"
                                }
                                span {
                                    style: "color: var(--color-accent-yellow);",
                                    "{metrics.xact_per_second:.1} xact/s"
                                }
                                if metrics.checkpoint_in_progress {
                                    span {
                                        style: "color: var(--color-accent-red); animation: blink 0.5s infinite;",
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
                

     

                // Remediation Recommendations
                section {
                    class: "recommendations-section",
                    style: "grid-column: 1 / -1; background: var(--color-bg-secondary); border-radius: 12px; border: 1px solid var(--color-border); overflow: hidden;",

                    div {
                        class: "section-header",
                        style: "padding: 1rem 1.5rem; border-bottom: 1px solid var(--color-border); display: flex; justify-content: space-between; align-items: center;",

                        h2 {
                            style: "margin: 0; font-size: 0.875rem; font-weight: 600; color: var(--color-accent-green); text-transform: uppercase; letter-spacing: 0.1em;",
                            "Remediation Logic"
                        }

                        div {
                            style: "font-size: 0.75rem; color: var(--color-text-secondary);",
                            "{current_state.recommendations.iter().filter(|r| r.applied_at.is_none()).count()} open"
                        }
                    }

                    RecommendationPanel {
                        recommendations: {
                            let mut recs = current_state.recommendations.clone();
                            recs.sort_by(|a, b| b.created_at.cmp(&a.created_at));
                            recs
                        },
                        on_apply: move |id| apply_recommendation(id),
                        on_dismiss: move |id| dismiss_recommendation(id),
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
        WsMessage::AlertFired(alert) => {
            current.alerts.push(alert);
            if current.alerts.len() > 500 {
                let drain_count = current.alerts.len().saturating_sub(500);
                current.alerts.drain(0..drain_count);
            }
        }
        WsMessage::AlertAcknowledged { alert_id } => {
            if let Some(alert) = current.alerts.iter_mut().find(|alert| alert.id == alert_id) {
                alert.acknowledged_at = Some(chrono::Utc::now());
            }
        }
        WsMessage::AlertResolved { alert_id } => {
            if let Some(alert) = current.alerts.iter_mut().find(|alert| alert.id == alert_id) {
                alert.resolved_at = Some(chrono::Utc::now());
            }
        }
        WsMessage::RecommendationGenerated(recommendation) => {
            current.recommendations.push(recommendation);
            if current.recommendations.len() > 500 {
                let drain_count = current.recommendations.len().saturating_sub(500);
                current.recommendations.drain(0..drain_count);
            }
        }
        WsMessage::RecommendationApplied {
            recommendation_id,
            result,
        } => {
            if let Some(rec) = current
                .recommendations
                .iter_mut()
                .find(|rec| rec.id == recommendation_id)
            {
                rec.applied_at = Some(chrono::Utc::now());
                rec.outcome = Some(if result == "dismissed" {
                    Outcome::Dismissed
                } else {
                    Outcome::Success
                });
            }
        }
        WsMessage::CostOverlayUpdate(overlay) => {
            current.cost_overlay = Some(overlay);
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
