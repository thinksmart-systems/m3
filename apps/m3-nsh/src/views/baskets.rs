//! Circle Overview (`CORE / WATCH / OUT / TOO HARD`) view (`⌘4`).

mod board;
mod header;
mod list;

use self::board::render_baskets_board;
use self::header::{render_filter_bar, render_pulse_strip};
use self::list::render_baskets_list;
use crate::components::{action_button, circle_tag_button, obsidian_card};
use crate::format::collect_circle_tags;
use crate::icons::{ICON_CLOSE, icon};
use crate::stores::{AppStore, BasketsViewMode, StatusQuickFilter, WorkspaceTab};
use crate::theme::*;
use crate::views::onboarding::onboarding_card;
use m3_core::i18n::UiLang;
use m3_core::model::Bucket;
use nsh_core::prelude::*;

pub(crate) fn bucket_wire_str(bucket: Bucket) -> &'static str {
    match bucket {
        Bucket::Core => "core",
        Bucket::Watch => "watch",
        Bucket::Out => "out",
        Bucket::TooHard => "too_hard",
    }
}

pub(crate) fn parse_bucket(raw: &str) -> Result<Bucket, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "core" | "in" => Ok(Bucket::Core),
        "watch" => Ok(Bucket::Watch),
        "out" => Ok(Bucket::Out),
        "too_hard" | "toohard" => Ok(Bucket::TooHard),
        _ => Err(format!(
            "unknown circle bucket `{raw}` (expected core|watch|out|too_hard)"
        )),
    }
}

fn resolve_target_ticker(arg: Option<&str>, store: AppStore) -> String {
    arg.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_uppercase)
        .unwrap_or_else(|| {
            untracked(|| store.selected_ticker.try_get())
                .unwrap_or_default()
                .trim()
                .to_ascii_uppercase()
        })
}

fn current_selected_bucket_value(store: AppStore) -> serde_json::Value {
    let ticker = untracked(|| store.selected_ticker.try_get()).unwrap_or_default();
    if ticker.trim().is_empty() {
        return serde_json::Value::Null;
    }
    untracked(|| {
        store.reports.with_untracked(|reps| {
            reps.iter()
                .find(|r| r.ticker.eq_ignore_ascii_case(ticker.trim()))
                .map(|r| serde_json::Value::String(bucket_wire_str(r.bucket).to_owned()))
                .unwrap_or(serde_json::Value::Null)
        })
    })
}

/// Registers Circle bucket filter (`Workspace`) and confirm-gated Human Sovereignty
/// controls (`Governance`) as headless Parts on the active owner.
pub fn register_baskets_controls(store: AppStore) {
    use std::collections::BTreeMap;

    use nsh_ui_sdk::{
        ActionOutcome, AgentItem, AgentScope, ButtonPartsConfig, SelectPartsConfig,
        use_button_parts, use_select_parts, with_agent_scope,
    };
    use serde_json::{Value, json};

    let ids_basket_filter = crate::agent_bridge::ids::WORKSPACE_BASKET_FILTER;
    let ids_tier = crate::agent_bridge::ids::GOV_CIRCLE_TIER;
    let ids_grad = crate::agent_bridge::ids::GOV_DIRECT_GRADUATION;
    let ids_remove = crate::agent_bridge::ids::GOV_REMOVE_FROM_CIRCLE;

    with_agent_scope(AgentScope::section("Workspace"), move || {
        let _ = use_select_parts(SelectPartsConfig::new(
            ids_basket_filter,
            "Circle Bucket Filter",
            vec![
                AgentItem::new("all", "All Buckets"),
                AgentItem::new("core", "IN · Core Circle"),
                AgentItem::new("watch", "WATCH · Watchlist"),
                AgentItem::new("out", "OUT · Outside Circle"),
                AgentItem::new("too_hard", "TOO HARD · Too Hard Pile"),
            ],
            move || {
                Some(
                    untracked(|| store.basket_filter.try_get())
                        .flatten()
                        .map(bucket_wire_str)
                        .unwrap_or("all")
                        .to_owned(),
                )
            },
            move |raw| {
                let target = if raw.trim().eq_ignore_ascii_case("all") {
                    None
                } else {
                    Some(parse_bucket(raw)?)
                };
                store.focus_basket(target);
                Ok(())
            },
        ));
    });

    with_agent_scope(AgentScope::section("Governance"), move || {
        let _ = use_select_parts(
            SelectPartsConfig::new(
                ids_tier,
                "Move Company Circle Tier",
                vec![
                    AgentItem::new("core", "IN · Core Circle"),
                    AgentItem::new("watch", "WATCH · Watchlist"),
                    AgentItem::new("out", "OUT · Outside Circle"),
                    AgentItem::new("too_hard", "TOO HARD · Too Hard Pile"),
                ],
                move || {
                    match current_selected_bucket_value(store) {
                        Value::String(s) => Some(s),
                        _ => None,
                    }
                },
                |_| Ok(()),
            )
            .confirm("Human Sovereignty: Confirm changing a company's Circle of Competence tier (IN / WATCH / OUT / TOO HARD). AI must never silently overwrite human judgment.")
            .extra_state_fn(move || {
                let ticker = untracked(|| store.selected_ticker.try_get()).unwrap_or_default();
                BTreeMap::from([("ticker".to_owned(), Value::String(ticker))])
            })
            .on_select_args(move |ctx, args: &[Value]| {
                let Some(raw_bucket) = args.first().and_then(Value::as_str) else {
                    return ActionOutcome::Error("expected target bucket string".to_owned());
                };
                let target = match parse_bucket(raw_bucket) {
                    Ok(b) => b,
                    Err(err) => return ActionOutcome::Error(err),
                };
                let ticker = resolve_target_ticker(args.get(1).and_then(Value::as_str), store);
                if ticker.is_empty() {
                    return ActionOutcome::Error(
                        "no target ticker selected for Circle tier transition".to_owned(),
                    );
                }
                store.move_company_bucket(&ticker, target);
                let actual = untracked(|| {
                    store.reports.with_untracked(|reps| {
                        reps.iter()
                            .find(|r| r.ticker.eq_ignore_ascii_case(&ticker))
                            .map(|r| r.bucket)
                    })
                });
                if actual != Some(target) {
                    return ActionOutcome::Error(format!(
                        "failed to move `{ticker}` to `{}` (company must exist in watchlist)",
                        bucket_wire_str(target)
                    ));
                }
                ctx.emit_commit();
                ActionOutcome::Ok
            }),
        );

        let _ = use_button_parts(
            ButtonPartsConfig::with_args(
                ids_grad,
                "Confirm Direct WATCH -> IN Graduation",
                move |ctx, args: &[Value]| {
                    let pending =
                        untracked(|| store.pending_graduation_ticker.try_get()).flatten();
                    let ticker = args
                        .first()
                        .and_then(Value::as_str)
                        .map(|s| resolve_target_ticker(Some(s), store))
                        .filter(|s| !s.is_empty())
                        .or(pending)
                        .or_else(|| {
                            let s = resolve_target_ticker(None, store);
                            (!s.is_empty()).then_some(s)
                        });
                    let Some(ticker) = ticker else {
                        return ActionOutcome::Error(
                            "no pending or selected ticker to graduate".to_owned(),
                        );
                    };
                    store.confirm_direct_graduation(&ticker);
                    ctx.emit_commit();
                    ActionOutcome::Ok
                },
            )
            .confirm("Human Sovereignty: Confirm bypassing the 3-round Feynman Defense soft gate to graduate this company directly into Core Circle (IN).")
            .extra_state_fn(move || {
                let pending = untracked(|| store.pending_graduation_ticker.try_get()).flatten();
                let selected = untracked(|| store.selected_ticker.try_get()).unwrap_or_default();
                BTreeMap::from([
                    ("pendingTicker".to_owned(), json!(pending)),
                    ("selectedTicker".to_owned(), Value::String(selected)),
                ])
            }),
        );

        let _ = use_button_parts(
            ButtonPartsConfig::with_args(
                ids_remove,
                "Remove Company From Circle",
                move |ctx, args: &[Value]| {
                    let ticker = resolve_target_ticker(args.first().and_then(Value::as_str), store);
                    if ticker.is_empty() {
                        return ActionOutcome::Error(
                            "no target ticker specified to remove from Circle".to_owned(),
                        );
                    }
                    store.remove_company_from_circle(&ticker);
                    ctx.emit_commit();
                    ActionOutcome::Ok
                },
            )
            .confirm("Human Sovereignty: Confirm removing this company from your Circle watchlist (human dossiers and journal entries remain preserved on disk).")
            .extra_state_fn(move || {
                let ticker = untracked(|| store.selected_ticker.try_get()).unwrap_or_default();
                BTreeMap::from([("ticker".to_owned(), Value::String(ticker))])
            }),
        );
    });
}

/// Renders the Circle Overview (`CORE` / `WATCH` / `OUT` / `TOO HARD`) view (`⌘4`).
pub fn baskets_view(store: AppStore) -> impl IntoElement {
    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(render_pulse_strip(store))
        .child(render_filter_bar(store))
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .child(dynamic(move || render_baskets_body(store))),
        )
}

fn render_baskets_body(store: AppStore) -> View {
    let l = store.lang.get();
    let reports = store.reports.get();
    if !store.startup_hydrated.get() && reports.is_empty() {
        return view().flex_1().min_h(px(0.0));
    }
    let tags = collect_circle_tags(&reports);
    let basket_filter = store.basket_filter.get();
    let circle_filter = store.circle_filter.get();
    let status_filter = store.status_filter.get();
    let mode = store.baskets_view_mode.get();
    let has_any_filter = basket_filter.is_some()
        || circle_filter.is_some()
        || status_filter != StatusQuickFilter::All;

    let mut root = view().w_full().flex().flex_col();

    if store.should_show_onboarding() {
        root = root.child(
            view()
                .px(px(20.0))
                .pt(px(16.0))
                .child(onboarding_card(store)),
        );
    }

    if !tags.is_empty() {
        root = root.child(
            view()
                .px(px(20.0))
                .pt(px(12.0))
                .flex()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(6.0))
                .children(tags.into_iter().map(|(tag, cnt)| {
                    let active = circle_filter.as_deref() == Some(tag.as_str());
                    let tag_click = tag.clone();
                    circle_tag_button(tag, active, true, Some(cnt), move || {
                        store.toggle_circle_filter(&tag_click);
                    })
                })),
        );
    }

    if reports.is_empty() && !has_any_filter {
        return root.child(
            view()
                .px(px(20.0))
                .pt(px(16.0))
                .pb(px(24.0))
                .child(render_empty_circle_card(store, l)),
        );
    }

    match mode {
        BasketsViewMode::Board => root.child(render_baskets_board(store, &reports, l)),
        BasketsViewMode::List => {
            root.child(render_baskets_list(store, &reports, has_any_filter, l))
        }
    }
}

fn render_empty_circle_card(store: AppStore, l: UiLang) -> View {
    obsidian_card()
        .p(px(24.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(view().w(px(7.0)).h(px(7.0)).rounded_full().bg(rgb(EMERALD_FG)))
                .child(
                    text(l.t("尚未建立个人能力圈", "Your Circle is Empty"))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_MD))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK_HERO)),
                ),
        )
        .child(
            text(
                l.t(
                    "M3 不会预置任何持仓或观察名单。建议从「全市场雷达」初筛公司先加入 WATCH 跟踪；读懂护城河并通过费曼答辩后再晋升为 IN（只有 IN 才会触发正式击球区提醒），不熟悉的领域果断放进 OUT 或 TOO HARD。",
                    "M3 ships with zero pre-loaded watchlists. Start by adding companies from Universe Radar to WATCH; promote them to IN once understood (only IN triggers formal Strike Zone alerts), and park unknowns in OUT or TOO HARD.",
                )
                .to_owned(),
            )
            .font_family(FONT_UI)
            .text_size(px(TEXT_SM))
            .line_height(px(19.0))
            .text_color(rgb(INK_SECONDARY)),
        )
        .child(
            view()
                .pt(px(4.0))
                .flex()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(10.0))
                .child(action_button(
                    l.t("前往全市场雷达", "Open Universe Radar"),
                    true,
                    move || store.open_tab(WorkspaceTab::Universe),
                ))
                .child(action_button(
                    l.t("打开简报收件箱", "Open Briefing Inbox"),
                    false,
                    move || store.open_tab(WorkspaceTab::Inbox),
                )),
        )
}

pub(super) fn cursor_rgb(store: AppStore, idx: usize, on: u32, off: u32) -> Rgba {
    rgb(if store.baskets_cursor_index.get() == idx {
        on
    } else {
        off
    })
}

pub(super) fn quick_move_strip(store: AppStore, ticker: &str, current: Bucket) -> View {
    let targets = [
        (Bucket::Watch, "W"),
        (Bucket::Core, "IN"),
        (Bucket::Out, "OUT"),
        (Bucket::TooHard, "TH"),
    ];
    let tk_remove = ticker.to_owned();
    view()
        .w(px(162.0))
        .flex_shrink_0()
        .px(px(4.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(4.0))
        .children(targets.into_iter().map(|(target, short)| {
            let active = target == current;
            let (fg, bg, br) = bucket_colors(target);
            let tk = ticker.to_owned();
            let mut pill = view()
                .px(px(6.0))
                .py(px(2.0))
                .rounded_xs()
                .border_1()
                .cursor_pointer()
                .on_press(move || {
                    if !active {
                        store.request_bucket_change(&tk, target);
                    }
                })
                .child(
                    text(short)
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_2XS))
                        .font_weight(if active {
                            FontWeight::BOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(rgb(if active { fg } else { INK_MUTED })),
                );
            if active {
                pill = pill.bg(rgba(bg)).border_color(rgba(br));
            } else {
                pill = pill
                    .bg(rgb(BG_WELL))
                    .border_color(rgb(BORDER_SUBTLE))
                    .hover(|s| s.bg(rgb(BG_HOVER)));
            }
            pill
        }))
        .child(
            view()
                .px(px(4.0))
                .py(px(3.0))
                .rounded_xs()
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .bg(rgb(BG_WELL))
                .hover(|s| s.bg(rgba(CORAL_BG)))
                .cursor_pointer()
                .on_press(move || store.remove_company_from_circle(&tk_remove))
                .child(icon(ICON_CLOSE, 10.0).text_color(rgb(INK_MUTED))),
        )
}
