use dioxus::prelude::*;
use pulse_shared::{RemediationRecommendation, SafetyLevel};

#[derive(PartialEq, Clone, Props)]
pub struct RecommendationPanelProps {
    pub recommendations: Vec<RemediationRecommendation>,
    pub on_apply: EventHandler<uuid::Uuid>,
    pub on_dismiss: EventHandler<uuid::Uuid>,
}

#[component]
pub fn RecommendationPanel(props: RecommendationPanelProps) -> Element {
    rsx! {
        div {
            style: "padding: 1rem; max-height: 320px; overflow-y: auto; display: flex; flex-direction: column; gap: 0.75rem;",

            if props.recommendations.is_empty() {
                div {
                    style: "padding: 1rem; border: 1px dashed #2a2a3e; border-radius: 8px; color: #777; text-align: center;",
                    "No recommendations yet"
                }
            }

            for recommendation in props.recommendations.iter() {
                {
                    let border = safety_color(recommendation.safety_level);
                    let confidence_color = confidence_color(recommendation.confidence);
                    let applied = recommendation.applied_at.is_some();
                    let status = if applied { "CLOSED" } else { "OPEN" };
                    let style = format!(
                        "padding: 0.75rem; border: 1px solid {border}; border-left: 4px solid {border}; border-radius: 8px; background: #0d0d14; display: grid; gap: 0.5rem;"
                    );
                    let safety_label = format!("{:?}", recommendation.safety_level);

                    rsx! {
                        div {
                            key: "{recommendation.id}",
                            style: style,

                            div {
                                style: "display: flex; justify-content: space-between; gap: 1rem; align-items: center;",

                                div {
                                    style: "font-size: 0.82rem; color: #e0e0e0; font-weight: 600;",
                                    "{recommendation.description}"
                                }

                                span {
                                    style: "font-size: 0.7rem; color: #111; background: {border}; padding: 0.15rem 0.4rem; border-radius: 4px; font-weight: 700;",
                                    "{status}"
                                }
                            }

                            div {
                                style: "font-size: 0.74rem; color: #9a9a9a;",
                                "Action: {recommendation.suggested_action}"
                            }

                            if let Some(impact) = recommendation.impact_estimate.as_ref() {
                                div {
                                    style: "font-size: 0.72rem; color: #7bb7ff;",
                                    "Impact: {impact}"
                                }
                            }

                            div {
                                style: "display: flex; gap: 0.5rem; align-items: center;",
                                span {
                                    style: "font-size: 0.68rem; color: #111; background: {confidence_color}; padding: 0.1rem 0.35rem; border-radius: 4px; font-weight: 700;",
                                    "{recommendation.confidence}%"
                                }
                                span {
                                    style: "font-size: 0.68rem; color: #c5c5c5; border: 1px solid #303040; padding: 0.1rem 0.35rem; border-radius: 4px;",
                                    "{safety_label}"
                                }
                            }

                            div {
                                style: "display: flex; gap: 0.5rem;",
                                button {
                                    style: "padding: 0.35rem 0.6rem; border-radius: 6px; border: 1px solid #2a2a3e; background: #111118; color: #ddd; font-size: 0.75rem; cursor: pointer;",
                                    disabled: applied || recommendation.safety_level != SafetyLevel::Safe,
                                    onclick: {
                                        let id = recommendation.id;
                                        move |_| props.on_apply.call(id)
                                    },
                                    "Apply"
                                }
                                button {
                                    style: "padding: 0.35rem 0.6rem; border-radius: 6px; border: 1px solid #2a2a3e; background: #111118; color: #ddd; font-size: 0.75rem; cursor: pointer;",
                                    disabled: applied,
                                    onclick: {
                                        let id = recommendation.id;
                                        move |_| props.on_dismiss.call(id)
                                    },
                                    "Dismiss"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn safety_color(level: SafetyLevel) -> &'static str {
    match level {
        SafetyLevel::Safe => "#00cc88",
        SafetyLevel::Caution => "#ffcc00",
        SafetyLevel::Danger => "#ff0040",
    }
}

fn confidence_color(confidence: u8) -> &'static str {
    match confidence {
        0..=59 => "#ff6a00",
        60..=79 => "#ffcc00",
        _ => "#00cc88",
    }
}
