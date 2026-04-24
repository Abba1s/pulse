use dioxus::prelude::*;
use pulse_shared::{AlertEvent, Severity};

#[derive(PartialEq, Clone, Props)]
pub struct AlertPanelProps {
    pub alerts: Vec<AlertEvent>,
    pub on_ack: EventHandler<uuid::Uuid>,
    pub on_resolve: EventHandler<uuid::Uuid>,
}

#[component]
pub fn AlertPanel(props: AlertPanelProps) -> Element {
    rsx! {
        div {
            style: "padding: 1rem; max-height: 320px; overflow-y: auto; display: flex; flex-direction: column; gap: 0.75rem;",

            if props.alerts.is_empty() {
                div {
                    style: "padding: 1rem; border: 1px dashed #2a2a3e; border-radius: 8px; color: #777; text-align: center;",
                    "No alerts fired yet"
                }
            }

            for alert in props.alerts.iter() {
                {
                    let border = severity_color(alert.severity);
                    let acked = alert.acknowledged_at.is_some();
                    let resolved = alert.resolved_at.is_some();
                    let status = if resolved {
                        "RESOLVED"
                    } else if acked {
                        "ACKNOWLEDGED"
                    } else {
                        "ACTIVE"
                    };
                    let fired = alert.fired_at.format("%Y-%m-%d %H:%M:%S UTC").to_string();
                    let style = format!(
                        "padding: 0.75rem; border: 1px solid {border}; border-left: 4px solid {border}; border-radius: 8px; background: #0d0d14; display: grid; gap: 0.5rem;"
                    );

                    rsx! {
                        div {
                            key: "{alert.id}",
                            style: style,

                            div {
                                style: "display: flex; justify-content: space-between; gap: 1rem; align-items: center;",
                                div {
                                    style: "font-size: 0.75rem; color: #bbb;",
                                    "{fired}"
                                }
                                span {
                                    style: "font-size: 0.7rem; color: #111; background: {border}; padding: 0.15rem 0.4rem; border-radius: 4px; font-weight: 700;",
                                    "{status}"
                                }
                            }

                            div {
                                style: "font-size: 0.9rem; color: #e4e4e4;",
                                "{alert.message}"
                            }

                            div {
                                style: "font-size: 0.75rem; color: #8a8a8a;",
                                "Resource: {alert.resource}"
                            }

                            div {
                                style: "display: flex; gap: 0.5rem;",
                                button {
                                    style: "padding: 0.35rem 0.6rem; border-radius: 6px; border: 1px solid #2a2a3e; background: #111118; color: #ddd; font-size: 0.75rem; cursor: pointer;",
                                    disabled: acked || resolved,
                                    onclick: {
                                        let id = alert.id;
                                        move |_| props.on_ack.call(id)
                                    },
                                    "Acknowledge"
                                }
                                button {
                                    style: "padding: 0.35rem 0.6rem; border-radius: 6px; border: 1px solid #2a2a3e; background: #111118; color: #ddd; font-size: 0.75rem; cursor: pointer;",
                                    disabled: resolved,
                                    onclick: {
                                        let id = alert.id;
                                        move |_| props.on_resolve.call(id)
                                    },
                                    "Resolve"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn severity_color(severity: Severity) -> &'static str {
    match severity {
        Severity::Info => "#00ccff",
        Severity::Warning => "#ffcc00",
        Severity::Critical => "#ff0040",
    }
}
