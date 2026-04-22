use dioxus::prelude::*;
use pulse_shared::WalMetrics;

#[derive(PartialEq, Clone, Props)]
pub struct WalHeartbeatProps {
    pub metrics: Option<WalMetrics>,
}

/// WAL Heartbeat Monitor - SVG line chart with rhythmic pulse visualization
#[component]
pub fn WalHeartbeat(props: WalHeartbeatProps) -> Element {
    let history = props
        .metrics
        .as_ref()
        .map(|m| m.history.clone())
        .unwrap_or_default();

    // Chart dimensions
    let width = 1200.0;
    let height = 200.0;
    let padding = 40.0;
    let chart_width = width - padding * 2.0;
    let chart_height = height - padding * 2.0;

    // Calculate scales
    let max_bytes = history
        .iter()
        .map(|p| p.bytes_per_second)
        .max()
        .unwrap_or(1)
        .max(1);

    let max_xact = history
        .iter()
        .map(|p| p.xact_rate)
        .max_by(|a, b| a.partial_cmp(b).unwrap())
        .unwrap_or(1.0)
        .max(1.0);

    // Generate path for bytes per second (main line)
    let _bytes_path = if history.len() >= 2 {
        let points: Vec<String> = history
            .iter()
            .enumerate()
            .map(|(i, point)| {
                let x = padding + (i as f64 / (history.len().max(2) as f64 - 1.0)) * chart_width;
                let y = height
                    - padding
                    - (point.bytes_per_second as f64 / max_bytes as f64) * chart_height;
                format!("{:.1},{:.1}", x, y)
            })
            .collect();

        format!("M {}", points.join(" L "))
    } else {
        String::new()
    };

    // Generate path for transaction rate (secondary line)
    let _xact_path = if history.len() >= 2 {
        let points: Vec<String> = history
            .iter()
            .enumerate()
            .map(|(i, point)| {
                let x = padding + (i as f64 / (history.len().max(2) as f64 - 1.0)) * chart_width;
                let y = height - padding - (point.xact_rate / max_xact) * chart_height * 0.5;
                format!("{:.1},{:.1}", x, y)
            })
            .collect();

        format!("M {}", points.join(" L "))
    } else {
        String::new()
    };

    // Calculate pulse intensity based on current throughput
    let current_bytes = props.metrics.as_ref().map(|m| m.bytes_per_second).unwrap_or(0);
    let pulse_intensity = (current_bytes as f64 / max_bytes as f64).min(1.0);
    let glow_opacity = 0.3 + pulse_intensity * 0.7;
    let glow_radius = 5.0 + pulse_intensity * 15.0;

    // Checkpoint ripple effect
    let checkpoint_active = props
        .metrics
        .as_ref()
        .map(|m| m.checkpoint_in_progress)
        .unwrap_or(false);
    let checkpoint_label = if checkpoint_active {
        "Checkpoint active"
    } else {
        "Checkpoint idle"
    };
    let bars = [
        20.0 + pulse_intensity * 30.0,
        15.0 + pulse_intensity * 25.0,
        25.0 + pulse_intensity * 35.0,
    ];

    rsx! {
        div {
            class: "wal-heartbeat",
            style: "position: relative; height: 250px; background: linear-gradient(180deg, #0d0d14 0%, #111118 100%); overflow: hidden; padding: 1rem; display: flex; flex-direction: column; justify-content: space-between;",

            div {
                style: "display: flex; justify-content: space-between; align-items: center; color: #888; font-size: 0.75rem;",
                span { "Bytes: {format_bytes(max_bytes)}" }
                span { "Xact: {max_xact:.1}" }
                span { "{checkpoint_label}" }
            }

            div {
                style: "display: flex; gap: 0.5rem; align-items: end; height: 140px; padding: 1rem 0;",
                for bar_height in bars {
                    div {
                        style: "width: 6px; height: {bar_height}px; background: linear-gradient(180deg, #00ff88, #00ccff); border-radius: 999px; box-shadow: 0 0 {glow_radius}px rgba(0, 255, 136, {glow_opacity});",
                    }
                }
            }

            div {
                style: "display: flex; justify-content: space-between; color: #666; font-size: 0.7rem;",
                span { "Last 60s" }
                span { "Now" }
            }

            if checkpoint_active {
                div {
                    style: "position: absolute; inset: 0; border: 1px solid rgba(255, 0, 64, 0.25); border-radius: 8px; pointer-events: none;",
                }
            }

            // CSS animations
            style {
                r#"
                @keyframes blink {{
                    0%, 50% {{ opacity: 1; }}
                    51%, 100% {{ opacity: 0.3; }}
                }}
                "#
            }
        }
    }
}

fn format_bytes(bytes: i64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB"];
    let mut size = bytes as f64;
    let mut unit_idx = 0;

    while size >= 1024.0 && unit_idx < UNITS.len() - 1 {
        size /= 1024.0;
        unit_idx += 1;
    }

    format!("{:.0}{}", size, UNITS[unit_idx])
}
