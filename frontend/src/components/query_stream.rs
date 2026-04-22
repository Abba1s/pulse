use dioxus::prelude::*;
use pulse_shared::{ActiveQuery, QueryState};

#[derive(PartialEq, Clone, Props)]
pub struct QueryStreamProps {
    pub queries: Vec<ActiveQuery>,
}

/// Query Stream - Terminal aesthetic with scrolling active queries
#[component]
pub fn QueryStream(props: QueryStreamProps) -> Element {
    // Auto-scroll to bottom effect
    let scroll_ref = use_signal(|| None as Option<web_sys::Element>);

    use_effect(move || {
        if let Some(element) = scroll_ref() {
            element.set_scroll_top(element.scroll_height());
        }
    });

    rsx! {
        div {
            class: "query-stream",
            style: "
                height: 400px;
                overflow-y: auto;
                background: #0a0a0f;
                font-family: 'JetBrains Mono', 'Fira Code', monospace;
                font-size: 0.75rem;
                line-height: 1.5;
            ",

            // Terminal header
            div {
                class: "terminal-header",
                style: "
                    position: sticky;
                    top: 0;
                    background: #111118;
                    border-bottom: 1px solid #1a1a2e;
                    padding: 0.5rem 1rem;
                    display: grid;
                    grid-template-columns: 60px 80px 100px 80px 1fr;
                    gap: 1rem;
                    font-weight: 600;
                    color: #666;
                    text-transform: uppercase;
                    font-size: 0.625rem;
                    letter-spacing: 0.05em;
                    z-index: 10;
                ",

                span { "PID" }
                span { "User" }
                span { "Duration" }
                span { "State" }
                span { "Query" }
            }

            // Query rows
            div {
                class: "query-rows",
                style: "padding: 0.5rem 0;",

                for query in props.queries.iter() {
                    QueryRow { query: query.clone() }
                }

                if props.queries.is_empty() {
                    div {
                        class: "empty-state",
                        style: "
                            padding: 2rem;
                            text-align: center;
                            color: #444;
                            font-style: italic;
                        ",
                        "No active queries"
                    }
                }
            }

            // Terminal scrollbar styling
            style {
                r#"
                .query-stream::-webkit-scrollbar {{
                    width: 8px;
                }}
                .query-stream::-webkit-scrollbar-track {{
                    background: #0a0a0f;
                }}
                .query-stream::-webkit-scrollbar-thumb {{
                    background: #1a1a2e;
                    border-radius: 4px;
                }}
                .query-stream::-webkit-scrollbar-thumb:hover {{
                    background: #2a2a3e;
                }}
                "#
            }
        }
    }
}

#[derive(PartialEq, Clone, Props)]
struct QueryRowProps {
    query: ActiveQuery,
}

#[component]
fn QueryRow(props: QueryRowProps) -> Element {
    let QueryRowProps { query } = props;
    let duration_ms = query.duration_ms();
    let phase_color = query.phase_color();
    let row_class = if query.is_long_running() {
        "query-row long-running"
    } else {
        "query-row"
    };

    // Format duration
    let duration_str = if duration_ms >= 60000 {
        format!("{}m {}s", duration_ms / 60000, (duration_ms % 60000) / 1000)
    } else if duration_ms >= 1000 {
        format!("{}.{:01}s", duration_ms / 1000, (duration_ms % 1000) / 100)
    } else {
        format!("{}ms", duration_ms)
    };

    // State badge styling
    let (state_bg, state_color) = match query.state {
        QueryState::Active => (format!("{}20", phase_color), phase_color.to_string()),
        QueryState::Idle => ("#33333340".to_string(), "#888888".to_string()),
        QueryState::IdleInTransaction => ("#ff00ff20".to_string(), "#ff00ff".to_string()),
        QueryState::Blocked => ("#ff004020".to_string(), "#ff0040".to_string()),
        _ => ("#44444440".to_string(), "#666666".to_string()),
    };
    let duration_style = format!(
        "color: {}; font-family: monospace; font-weight: 600;",
        phase_color
    );
    let state_style = format!(
        "display: inline-block; padding: 2px 6px; border-radius: 3px; background: {}; color: {}; font-size: 0.625rem; text-transform: uppercase; letter-spacing: 0.05em; text-align: center;",
        state_bg,
        state_color
    );
    let query_title = query.query.as_deref().unwrap_or("").to_string();

    // Truncate query text
    let query_text = query
        .query
        .as_ref()
        .map(|q| {
            let trimmed = q.trim();
            if trimmed.len() > 80 {
                format!("{}...", &trimmed[..80])
            } else {
                trimmed.to_string()
            }
        })
        .unwrap_or_else(|| "-".to_string());

    rsx! {
        div {
            class: row_class,
            style: "
                display: grid;
                grid-template-columns: 60px 80px 100px 80px 1fr;
                gap: 1rem;
                padding: 0.5rem 1rem;
                border-bottom: 1px solid #0d0d14;
                align-items: center;
                transition: background 0.15s ease-out;
                animation: slide-in 0.2s ease-out;
            ",

            // PID
            span {
                style: "color: #666; font-family: monospace;",
                "{query.pid}"
            }

            // Username
            span {
                style: "color: #888; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;",
                "{query.usename.as_deref().unwrap_or(\"-\")}"
            }

            // Duration with color coding
            span {
                style: duration_style,
                "{duration_str}"
            }

            // State badge
            span {
                style: state_style,
                "{format_state(&query.state)}"
            }

            // Query text
            span {
                style: "
                    color: #e0e0e0;
                    overflow: hidden;
                    text-overflow: ellipsis;
                    white-space: nowrap;
                    font-family: monospace;
                ",
                title: query_title,
                "{query_text}"
            }

            // Animations and hover effects
            style {
                r#"
                @keyframes slide-in {{
                    from {{
                        opacity: 0;
                        transform: translateX(-10px);
                    }}
                    to {{
                        opacity: 1;
                        transform: translateX(0);
                    }}
                }}
                .query-row:hover {{
                    background: #111118;
                }}
                .long-running {{
                    animation: pulse-row 1s ease-in-out infinite alternate;
                }}
                @keyframes pulse-row {{
                    from {{
                        background: transparent;
                    }}
                    to {{
                        background: {phase_color}10;
                    }}
                }}
                "#
            }
        }
    }
}

fn format_state(state: &QueryState) -> &'static str {
    match state {
        QueryState::Active => "ACTIVE",
        QueryState::Idle => "IDLE",
        QueryState::IdleInTransaction => "IDLE IN TX",
        QueryState::IdleInTransactionAborted => "IDLE ABORT",
        QueryState::FastpathFunctionCall => "FASTPATH",
        QueryState::Disabled => "DISABLED",
        QueryState::Blocked => "BLOCKED",
        QueryState::Unknown => "UNKNOWN",
    }
}
