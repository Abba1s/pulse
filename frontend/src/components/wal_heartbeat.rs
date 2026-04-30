use dioxus::prelude::*;
use pulse_shared::WalMetrics;

#[derive(PartialEq, Clone, Props)]
pub struct WalHeartbeatProps {
    pub metrics: Option<WalMetrics>,
}

/// WAL Heartbeat Monitor - Modern multi-metric dashboard
#[component]
pub fn WalHeartbeat(props: WalHeartbeatProps) -> Element {
    let metrics = props.metrics.clone();
    let history = metrics
        .as_ref()
        .map(|m| m.history.clone())
        .unwrap_or_default();

    // Calculate statistics
    let (current_bytes, current_xact, checkpoint_active, avg_bytes, max_bytes, max_xact) = if let Some(m) = metrics.as_ref() {
        let max_b = history.iter().map(|p| p.bytes_per_second).max().unwrap_or(1).max(1);
        let avg_b = if !history.is_empty() {
            history.iter().map(|p| p.bytes_per_second).sum::<i64>() / history.len() as i64
        } else {
            0
        };
        let max_x = history.iter().map(|p| p.xact_rate).max_by(|a, b| a.partial_cmp(b).unwrap()).unwrap_or(1.0).max(1.0);
        (m.bytes_per_second, m.xact_per_second, m.checkpoint_in_progress, avg_b, max_b, max_x)
    } else {
        (0, 0.0, false, 0, 1, 1.0)
    };

    // Calculate sparkline
    let sparkline_points: Vec<(f64, f64)> = if history.len() >= 2 {
        let max_for_line = max_bytes.max(1);
        history
            .iter()
            .enumerate()
            .map(|(i, point)| {
                let x = (i as f64 / (history.len().max(2) - 1) as f64) * 200.0;
                let y = 40.0 - (point.bytes_per_second as f64 / max_for_line as f64) * 30.0;
                (x, y)
            })
            .collect()
    } else {
        vec![]
    };

    let sparkline_path = if !sparkline_points.is_empty() {
        let points_str: Vec<String> = sparkline_points
            .iter()
            .map(|(x, y)| format!("{:.1},{:.1}", x, y))
            .collect();
        format!("M {}", points_str.join(" L "))
    } else {
        String::new()
    };

    // Progress calculation
    let bytes_progress = ((current_bytes as f64 / max_bytes.max(1) as f64) * 100.0).min(100.0);
    let xact_progress = ((current_xact / max_xact) * 100.0).min(100.0);
    let checkpoint_glow = if checkpoint_active { "0 0 12px rgba(255, 0, 64, 0.6)" } else { "none" };
    let checkpoint_color = if checkpoint_active { "var(--color-accent-red)" } else { "var(--color-accent-green)" };

    rsx! {
        div {
            class: "wal-heartbeat",
            style: "background: var(--color-bg-secondary); border: 1px solid var(--color-border); border-radius: 12px; padding: 1.5rem; display: grid; grid-template-columns: repeat(auto-fit, minmax(280px, 1fr)); gap: 1.5rem; min-height: 280px;",

            // Primary Metric Card - Bytes/sec
            div {
                style: "display: flex; flex-direction: column; gap: 1rem;",

                div {
                    style: "display: flex; justify-content: space-between; align-items: flex-start;",
                    
                    div {
                        h3 {
                            style: "margin: 0; font-size: 0.875rem; font-weight: 600; color: var(--color-text-secondary); text-transform: uppercase; letter-spacing: 0.05em;",
                            "Write Throughput"
                        }
                        p {
                            style: "margin: 0.5rem 0 0 0; font-size: 1.75rem; font-weight: 700; color: var(--color-accent-green); font-family: var(--font-mono);",
                            "{format_bytes(current_bytes)}/s"
                        }
                    }

                    div {
                        style: "font-size: 0.7rem; color: var(--color-text-muted); text-align: right;",
                        p { style: "margin: 0;", "Peak: {format_bytes(max_bytes)}" }
                        p { style: "margin: 0.25rem 0 0 0;", "Avg: {format_bytes(avg_bytes)}" }
                    }
                }

                // Progress bar
                div {
                    style: "height: 8px; background: var(--color-bg-tertiary); border-radius: 4px; overflow: hidden; position: relative;",
                    
                    div {
                        style: "height: 100%; width: {bytes_progress}%; background: linear-gradient(90deg, var(--color-accent-green), var(--color-accent-blue)); border-radius: 4px; transition: width 0.3s ease; box-shadow: 0 0 8px rgba(0, 255, 136, 0.4);",
                    }
                }

                // Sparkline
                svg {
                    style: "width: 100%; height: 50px; margin-top: 0.5rem;",
                    view_box: "0 0 200 50",
                    preserve_aspect_ratio: "none",
                    
                    // Grid lines
                    line {
                        x1: "0", y1: "40",
                        x2: "200", y2: "40",
                        stroke: "var(--color-border)",
                        stroke_width: "1",
                        opacity: "0.3",
                    }
                    line {
                        x1: "0", y1: "25",
                        x2: "200", y2: "25",
                        stroke: "var(--color-border)",
                        stroke_width: "0.5",
                        opacity: "0.1",
                    }

                    // Sparkline path
                    if !sparkline_path.is_empty() {
                        path {
                            d: "{sparkline_path}",
                            stroke: "var(--color-accent-green)",
                            stroke_width: "2",
                            fill: "none",
                            stroke_linecap: "round",
                            stroke_linejoin: "round",
                        }
                    }
                }
            }

            // Secondary Metric Card - Transaction Rate
            div {
                style: "display: flex; flex-direction: column; gap: 1rem;",

                div {
                    style: "display: flex; justify-content: space-between; align-items: flex-start;",
                    
                    div {
                        h3 {
                            style: "margin: 0; font-size: 0.875rem; font-weight: 600; color: var(--color-text-secondary); text-transform: uppercase; letter-spacing: 0.05em;",
                            "Transaction Rate"
                        }
                        p {
                            style: "margin: 0.5rem 0 0 0; font-size: 1.75rem; font-weight: 700; color: var(--color-accent-blue); font-family: var(--font-mono);",
                            "{current_xact:.1} xact/s"
                        }
                    }

                    div {
                        style: "font-size: 0.7rem; color: var(--color-text-muted); text-align: right;",
                        p { style: "margin: 0;", "Peak: {max_xact:.1}" }
                        p { style: "margin: 0.25rem 0 0 0;", "Avg: {(history.iter().map(|p| p.xact_rate).sum::<f64>() / history.len().max(1) as f64):.1}" }
                    }
                }

                // Progress bar
                div {
                    style: "height: 8px; background: var(--color-bg-tertiary); border-radius: 4px; overflow: hidden;",
                    
                    div {
                        style: "height: 100%; width: {xact_progress}%; background: linear-gradient(90deg, var(--color-accent-blue), var(--color-accent-yellow)); border-radius: 4px; transition: width 0.3s ease; box-shadow: 0 0 8px rgba(0, 204, 255, 0.4);",
                    }
                }

                // Status indicators
                div {
                    style: "display: grid; grid-template-columns: 1fr 1fr; gap: 0.75rem;",

                    div {
                        style: "background: var(--color-bg-tertiary); border: 1px solid var(--color-border); border-radius: 8px; padding: 0.75rem; text-align: center;",
                        
                        p { style: "margin: 0; font-size: 0.7rem; color: var(--color-text-muted);", "Last 60s" }
                        p { style: "margin: 0.25rem 0 0 0; font-size: 0.875rem; font-weight: 600; color: var(--color-text-primary);", if history.len() > 0 { "{history.len()}" } else { "0" } }
                    }

                    div {
                        style: "background: var(--color-bg-tertiary); border: 1px solid var(--color-border); border-radius: 8px; padding: 0.75rem; text-align: center;",
                        
                        p { style: "margin: 0; font-size: 0.7rem; color: var(--color-text-muted);", "Samples" }
                        p { style: "margin: 0.25rem 0 0 0; font-size: 0.875rem; font-weight: 600; color: var(--color-text-primary);", "{history.len()}" }
                    }
                }
            }

            // Checkpoint Status Card
            div {
                style: "display: flex; flex-direction: column; gap: 1rem;",

                div {
                    h3 {
                        style: "margin: 0; font-size: 0.875rem; font-weight: 600; color: var(--color-text-secondary); text-transform: uppercase; letter-spacing: 0.05em;",
                        "Checkpoint Status"
                    }
                }

                div {
                    style: "display: flex; align-items: center; gap: 1rem;",

                    div {
                        style: "width: 60px; height: 60px; border-radius: 12px; background: var(--color-bg-tertiary); border: 2px solid {checkpoint_color}; display: flex; align-items: center; justify-content: center; box-shadow: {checkpoint_glow}; transition: all 0.3s ease;",
                        
                        span {
                            style: "font-size: 1.75rem;",
                            if checkpoint_active { "⚡" } else { "✓" }
                        }
                    }

                    div {
                        h4 {
                            style: "margin: 0; font-size: 0.875rem; font-weight: 600; color: {checkpoint_color};",
                            if checkpoint_active { "Checkpoint Active" } else { "Checkpoint Idle" }
                        }
                        p {
                            style: "margin: 0.25rem 0 0 0; font-size: 0.75rem; color: var(--color-text-muted);",
                            if checkpoint_active { 
                                "Database is writing checkpoint" 
                            } else { 
                                "Ready for next checkpoint" 
                            }
                        }
                    }
                }

                // Health indicator
                div {
                    style: "background: var(--color-bg-tertiary); border-radius: 8px; padding: 1rem; text-align: center;",
                    
                    p { style: "margin: 0; font-size: 0.7rem; color: var(--color-text-muted);", "WAL Health" }
                    p { style: "margin: 0.5rem 0 0 0; font-size: 1.25rem; font-weight: 700; color: var(--color-accent-green);", "Optimal" }
                }
            }

            // CSS for animations
            style {
                r#"
                @keyframes pulse-glow {{
                    0% {{ box-shadow: 0 0 12px rgba(255, 0, 64, 0.6); }}
                    50% {{ box-shadow: 0 0 20px rgba(255, 0, 64, 0.8); }}
                    100% {{ box-shadow: 0 0 12px rgba(255, 0, 64, 0.6); }}
                }}
                "#
            }
        }
    }
}

fn format_bytes(bytes: i64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    let mut size = bytes as f64;
    let mut unit_idx = 0;

    while size >= 1024.0 && unit_idx < UNITS.len() - 1 {
        size /= 1024.0;
        unit_idx += 1;
    }

    format!("{:.1}{}", size, UNITS[unit_idx])
}
