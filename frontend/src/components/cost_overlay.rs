use dioxus::prelude::*;
use pulse_shared::{CostOverlay, PressureLevel, ResourceType};

#[derive(PartialEq, Clone, Props)]
pub struct CostOverlayPanelProps {
    pub overlay: Option<CostOverlay>,
}

#[component]
pub fn CostOverlayPanel(props: CostOverlayPanelProps) -> Element {
    let Some(overlay) = props.overlay else {
        return rsx! {
            div {
                style: "padding: 1rem; color: #888; border: 1px dashed #2a2a3e; border-radius: 8px;",
                "Cost overlay is warming up..."
            }
        };
    };

    let projection_text = overlay.projection.as_ref().map(|projection| {
        format!(
            "{}d forecast: {:.1} GB storage, peak {} IOPS, recommend {} (delta {:.2} {})",
            projection.horizon_days,
            projection.projected_storage_gb,
            projection.projected_iops_peak,
            projection.recommended_instance_tier,
            projection.estimated_cost_delta,
            overlay.currency,
        )
    });

    rsx! {
        div {
            style: "display: grid; gap: 0.75rem;",

            div {
                style: "font-size: 0.84rem; color: #d7d7d7;",
                "Estimated monthly spend: {overlay.estimated_monthly_spend:.2} {overlay.currency}"
            }

            div {
                style: "display: grid; grid-template-columns: repeat(auto-fit, minmax(160px, 1fr)); gap: 0.6rem;",

                for pressure in overlay.resource_pressures.iter() {
                    {
                        let color = pressure_color(pressure.pressure_level);
                        let fill = (pressure.current_utilization.clamp(0.0, 1.0) * 100.0).round();
                        let label = format!("{:?}", pressure.resource);
                        let level = format!("{:?}", pressure.pressure_level);

                        rsx! {
                            div {
                                key: "{label}",
                                style: "border: 1px solid #2a2a3e; border-radius: 8px; padding: 0.6rem; background: #0d0d14;",

                                div { style: "font-size: 0.72rem; color: #bdbdbd;", "{label}" }
                                div { style: "font-size: 0.72rem; color: {color};", "{level}" }
                                div {
                                    style: "margin-top: 0.35rem; height: 8px; background: #1b1b2b; border-radius: 999px; overflow: hidden;",
                                    div {
                                        style: "height: 100%; width: {fill}%; background: {color}; transition: width 0.2s ease;",
                                    }
                                }
                                div {
                                    style: "margin-top: 0.25rem; font-size: 0.68rem; color: #919191;",
                                    "{fill}% util, {pressure.headroom_percent:.1}% headroom"
                                }
                            }
                        }
                    }
                }
            }

            if let Some(text) = projection_text {
                div {
                    style: "font-size: 0.76rem; color: #9bc9ff;",
                    "{text}"
                }
            }
        }
    }
}

pub fn pressure_for_resource(overlay: &Option<CostOverlay>, resource: ResourceType) -> Option<f64> {
    overlay
        .as_ref()
        .and_then(|overlay| {
            overlay
                .resource_pressures
                .iter()
                .find(|pressure| pressure.resource == resource)
                .map(|pressure| pressure.current_utilization)
        })
}

fn pressure_color(level: PressureLevel) -> &'static str {
    match level {
        PressureLevel::Low => "#00cc88",
        PressureLevel::Moderate => "#ffcc00",
        PressureLevel::High => "#ff7a00",
        PressureLevel::Critical => "#ff0040",
    }
}
