use dioxus::prelude::*;
use pulse_shared::TableBloatInfo;

#[derive(PartialEq, Clone, Props)]
pub struct TableBloatHeatmapProps {
    pub tables: Vec<TableBloatInfo>,
}

#[derive(Clone)]
struct HeatmapCard {
    table: TableBloatInfo,
    cell_style: String,
    name_style: String,
    ratio_style: String,
    table_name: String,
    bloat_ratio: String,
}

#[derive(Clone)]
struct DetailData {
    title: String,
    detail_style: String,
    stats_style: String,
    size_pretty: String,
    live_tuples: String,
    dead_tuples: String,
    bloat_ratio: String,
    seq_scans: String,
    idx_scans: String,
    hot_update_ratio: String,
    last_vacuum: String,
    last_autovacuum: String,
}

/// Table Bloat Heatmap - Grid visualization with simple detail panel.
#[component]
pub fn TableBloatHeatmap(props: TableBloatHeatmapProps) -> Element {
    let mut selected_table = use_signal(|| None as Option<TableBloatInfo>);

    let mut sorted_tables = props.tables.clone();
    sorted_tables.sort_by(|a, b| {
        b.bloat_ratio
            .partial_cmp(&a.bloat_ratio)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let heatmap_cards: Vec<HeatmapCard> = sorted_tables
        .into_iter()
        .take(48)
        .map(|table| {
            let color = table.color_hex().to_string();
            let cell_style = format!("aspect-ratio: 1; border-radius: 4px; cursor: pointer; padding: 0.35rem; display: flex; flex-direction: column; justify-content: center; align-items: center; background: {color}20; border: 1px solid {color}; box-shadow: 0 0 8px {color}33;");
            let name_style = "font-size: 0.625rem; color: #e0e0e0; text-align: center; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; width: 100%;".to_string();
            let ratio_style = format!("font-size: 0.5rem; color: {color}; margin-top: 2px;");
            let table_name = table.table_name.clone();
            let bloat_ratio = format_percent(table.bloat_ratio);

            HeatmapCard {
                table,
                cell_style,
                name_style,
                ratio_style,
                table_name,
                bloat_ratio,
            }
        })
        .collect();

    let selected_detail = selected_table().map(|table| DetailData {
        title: format!("{}.{}", table.schema, table.table_name),
        detail_style: "width: 280px; background: #0d0d14; border-radius: 8px; border: 1px solid #1a1a2e; padding: 1rem;".to_string(),
        stats_style: "display: flex; flex-direction: column; gap: 0.75rem; font-size: 0.75rem;".to_string(),
        size_pretty: table.size_pretty.clone(),
        live_tuples: table.live_tuples.to_string(),
        dead_tuples: table.dead_tuples.to_string(),
        bloat_ratio: format_percent(table.bloat_ratio),
        seq_scans: table.seq_scans.to_string(),
        idx_scans: table.idx_scans.to_string(),
        hot_update_ratio: format_percent(table.hot_update_ratio),
        last_vacuum: table
            .last_vacuum
            .map(|value| value.format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_else(|| "-".to_string()),
        last_autovacuum: table
            .last_autovacuum
            .map(|value| value.format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_else(|| "-".to_string()),
    });

    rsx! {
        div {
            class: "table-bloat-heatmap",
            style: "display: flex; gap: 1rem; height: 100%;",

            div {
                class: "heatmap-grid",
                style: "flex: 1; display: grid; grid-template-columns: repeat(auto-fill, minmax(80px, 1fr)); gap: 4px; max-height: 400px; overflow-y: auto;",

                for card in heatmap_cards {
                    div {
                        class: "heatmap-cell",
                        style: card.cell_style,
                        onclick: move |_| selected_table.set(Some(card.table.clone())),

                        div {
                            style: card.name_style,
                            {card.table_name}
                        }
                        div {
                            style: card.ratio_style,
                            {card.bloat_ratio}
                        }
                    }
                }
            }

            if let Some(detail) = selected_detail {
                div {
                    class: "detail-panel",
                    style: detail.detail_style,

                    h3 {
                        style: "margin: 0 0 1rem 0; font-size: 0.875rem; color: #e0e0e0; word-break: break-all;",
                        {detail.title}
                    }

                    div {
                        class: "detail-stats",
                        style: detail.stats_style,

                        div { "Size: {detail.size_pretty}" }
                        div { "Live Tuples: {detail.live_tuples}" }
                        div { "Dead Tuples: {detail.dead_tuples}" }
                        div { "Bloat Ratio: {detail.bloat_ratio}" }
                        div { "Seq Scans: {detail.seq_scans}" }
                        div { "Index Scans: {detail.idx_scans}" }
                        div { "Hot Update Ratio: {detail.hot_update_ratio}" }
                        div { "Last Vacuum: {detail.last_vacuum}" }
                        div { "Last Autovacuum: {detail.last_autovacuum}" }
                    }

                    button {
                        style: "margin-top: 1rem; width: 100%; padding: 0.5rem; background: #1a1a2e; border: 1px solid #2a2a3e; border-radius: 4px; color: #888; font-size: 0.75rem; cursor: pointer; transition: all 0.2s;",
                        onclick: move |_| selected_table.set(None),
                        "Close"
                    }
                }
            }
        }
    }
}

fn format_percent(ratio: f64) -> String {
    format!("{:.1}%", ratio * 100.0)
}
