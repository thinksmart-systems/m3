//! Living Industry Primer parser/renderer and 4-Lens research artifact card.

use crate::components::{action_button, animate_shell_spring, badge_pill, obsidian_card};
use crate::platform_desktop::{copy_text_with_notice, reveal_workspace_dir};
use crate::stores::{AlanCanvasTab, AlanScope, AppStore};
use crate::theme::*;
use m3_core::i18n::UiLang;
use m3_core::industry::IndustryProfile;
use m3_core::industry_research::IndustryPerspective;
use nsh_core::prelude::*;
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
struct PrimerSection {
    heading: String,
    body: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ParsedIndustryPrimer {
    title: String,
    metadata: Vec<(String, String)>,
    sections: Vec<PrimerSection>,
    sec_citations: Vec<String>,
    web_citations: Vec<String>,
    human_notes_readonly: Option<String>,
}

// ── Living Industry Primer + Source Separation ───────────────────────────────

pub(super) fn render_primer_card(store: AppStore, profile: &IndustryProfile) -> View {
    let slug = profile.slug.clone();
    let slug_for_live = slug.clone();
    let slug_for_parsed = slug.clone();

    obsidian_card()
        .w_full()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .w_full()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            text(move || {
                                store
                                    .lang
                                    .get()
                                    .t("行业活手册", "Living Industry Primer")
                                    .to_owned()
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_MD))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK_HERO)),
                        )
                        .child(badge_pill("SEC 10-K", EMERALD_FG, EMERALD_BG, EMERALD_BORDER))
                        .child(badge_pill("Web", SKY_FG, SKY_BG, SKY_BORDER)),
                )
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(action_button(
                            move || {
                                store
                                    .lang
                                    .get()
                                    .t("复制 Markdown", "Copy Markdown")
                                    .to_owned()
                            },
                            false,
                            move || {
                                let md = store
                                    .industry_primer_md
                                    .get_untracked()
                                    .unwrap_or_default();
                                if md.trim().is_empty() {
                                    let l = store.lang.get_untracked();
                                    store.set_info_notice(
                                        l.t("尚无活手册内容可复制", "No primer markdown to copy")
                                            .to_owned(),
                                    );
                                } else {
                                    copy_text_with_notice(store, md, "Industry Primer");
                                }
                            },
                        ))
                        .child(action_button(
                            move || store.lang.get().t("在 Finder 显示", "Reveal File").to_owned(),
                            false,
                            move || {
                                let path = store
                                    .paths
                                    .get_untracked()
                                    .industry_primer_path(&slug);
                                if path.exists() {
                                    reveal_workspace_dir(&path);
                                } else {
                                    let dir = store.paths.get_untracked().industries_dir();
                                    reveal_workspace_dir(&dir);
                                }
                            },
                        )),
                ),
        )
        .child(dynamic(move || {
            let l = store.lang.get();
            let is_streaming_this = store.industry_research_running.get()
                && store.industry_research_slug.get().as_deref() == Some(slug_for_live.as_str())
                && store.industry_live_perspectives.with(|m| !m.is_empty());

            if is_streaming_this {
                let live_md = store.industry_live_perspectives.with(|m| {
                    m.iter()
                        .map(|(k, v)| format!("## {k}\n{v}"))
                        .collect::<Vec<_>>()
                        .join("\n\n")
                });
                return view()
                    .w_full()
                    .p(px(14.0))
                    .rounded_sm()
                    .bg(rgb(BG_WELL))
                    .border_1()
                    .border_color(rgba(VIOLET_BORDER))
                    .child(
                        text(live_md)
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_XS))
                            .line_height(px(20.0))
                            .text_color(rgb(INK_PRIMARY))
                            .selectable(true),
                    )
                    .into_element();
            }

            let primer_opt = store.industry_primer_md.get();
            let Some(md) = primer_opt.filter(|s| !s.trim().is_empty()) else {
                return view()
                    .w_full()
                    .p(px(14.0))
                    .rounded_sm()
                    .bg(rgb(BG_WELL))
                    .border_1()
                    .border_color(rgb(BORDER_HAIRLINE))
                    .child(
                        text(
                            l.t(
                                "尚未生成行业活手册。点击上方「生成 / 刷新行业 4 视角深研」，系统将自动拉取代表公司 SEC 10-K、结合 DuckDB 财务矩阵与公开网页搜索，写出产业链、护城河、历史死法与关键 KPI 活手册（严格分离 SEC 10-K 与 Web 出处，并永久保留 ## Human Notes）。",
                                "No primer yet. Click 'Generate / Refresh Industry 4-Lens' above to synthesize Value Chain, Moats, Failure Modes & Key KPIs from SEC 10-K, DuckDB & bounded Web Search with strict SEC vs Web citation separation and protected ## Human Notes.",
                            )
                            .to_owned(),
                        )
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .line_height(px(19.0))
                        .text_color(rgb(INK_MUTED)),
                    )
                    .into_element();
            };

            let parsed = parse_industry_primer(&md);
            render_parsed_primer(store, &slug_for_parsed, parsed, l).into_element()
        }))
}

fn render_parsed_primer(
    store: AppStore,
    slug: &str,
    parsed: ParsedIndustryPrimer,
    l: UiLang,
) -> View {
    let mut container = view().w_full().flex().flex_col().gap(px(10.0));

    if !parsed.metadata.is_empty() {
        container = container.child(
            view()
                .w_full()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(6.0))
                .children(parsed.metadata.into_iter().map(|(k, v)| {
                    badge_pill(format!("{k}: {v}"), INK_SECONDARY, BG_WELL, BORDER_SUBTLE)
                })),
        );
    }

    for sec in parsed.sections {
        if sec.body.trim().is_empty() {
            continue;
        }
        let slug_anchor = slug.to_owned();
        let heading_anchor = sec.heading.clone();
        let seed_prompt = match l {
            UiLang::Zh => format!(
                "围绕行业活手册「{}」章节，请结合代表公司 10-K 与同业财务矩阵展开深挖。",
                sec.heading
            ),
            UiLang::En => format!(
                "Regarding the '{}' section in the Living Industry Primer, inspect representative 10-K filings and the peer matrix.",
                sec.heading
            ),
        };
        container = container.child(
            view()
                .w_full()
                .p(px(12.0))
                .rounded_sm()
                .bg(rgb(BG_WELL))
                .border_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            text(sec.heading)
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_SM))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(INK_HERO)),
                        )
                        .child(action_button(
                            l.t("问 Alan ↗", "Ask Alan ↗").to_owned(),
                            false,
                            move || {
                                animate_shell_spring();
                                store.open_alan_with_anchor(
                                    AlanScope::Industry(slug_anchor.clone()),
                                    &heading_anchor,
                                    &seed_prompt,
                                );
                            },
                        )),
                )
                .child(
                    text(sec.body)
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .line_height(px(19.0))
                        .text_color(rgb(INK_PRIMARY))
                        .selectable(true),
                ),
        );
    }

    // Strict Source Separation panel
    container = container.child(
        view()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(10.0))
            .child(
                view()
                    .flex_1()
                    .min_w(px(260.0))
                    .p(px(12.0))
                    .rounded_sm()
                    .bg(rgba(EMERALD_BG))
                    .border_1()
                    .border_color(rgba(EMERALD_BORDER))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        view()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(badge_pill(
                                l.t("一手 SEC 10-K 出处", "SEC 10-K Primary Citations")
                                    .to_owned(),
                                EMERALD_FG,
                                EMERALD_BG,
                                EMERALD_BORDER,
                            ))
                            .child(
                                text(format!("{}", parsed.sec_citations.len()))
                                    .font_family(FONT_MONO_NUM)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(EMERALD_FG)),
                            ),
                    )
                    .child(if parsed.sec_citations.is_empty() {
                        text(
                            l.t(
                                "本地 DuckDB / SEC 10-K 切片（无额外行内标签）",
                                "Local DuckDB / SEC 10-K chunks",
                            )
                            .to_owned(),
                        )
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_MUTED))
                    } else {
                        text(parsed.sec_citations.join("\n"))
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_2XS))
                            .line_height(px(17.0))
                            .text_color(rgb(INK_PRIMARY))
                            .selectable(true)
                    }),
            )
            .child(
                view()
                    .flex_1()
                    .min_w(px(260.0))
                    .p(px(12.0))
                    .rounded_sm()
                    .bg(rgba(SKY_BG))
                    .border_1()
                    .border_color(rgba(SKY_BORDER))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        view()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(badge_pill(
                                l.t("公开网页来源 (External Web)", "Public Web Citations")
                                    .to_owned(),
                                SKY_FG,
                                SKY_BG,
                                SKY_BORDER,
                            ))
                            .child(
                                text(format!("{}", parsed.web_citations.len()))
                                    .font_family(FONT_MONO_NUM)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(SKY_FG)),
                            ),
                    )
                    .child(if parsed.web_citations.is_empty() {
                        text(
                            l.t("本次未引用外部网页来源", "No external web citations")
                                .to_owned(),
                        )
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_MUTED))
                    } else {
                        text(parsed.web_citations.join("\n"))
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_2XS))
                            .line_height(px(17.0))
                            .text_color(rgb(INK_PRIMARY))
                            .selectable(true)
                    }),
            ),
    );

    if let Some(notes) = parsed.human_notes_readonly {
        container = container.child(
            view()
                .w_full()
                .p(px(12.0))
                .rounded_sm()
                .bg(rgba(GOLD_BG))
                .border_1()
                .border_color(rgba(GOLD_BORDER))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(badge_pill(
                    l.t(
                        "## Human Notes（受保护 · 只读展示）",
                        "## Human Notes (Protected · Read-Only)",
                    )
                    .to_owned(),
                    GOLD_FG,
                    GOLD_BG,
                    GOLD_BORDER,
                ))
                .child(
                    text(notes)
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .line_height(px(19.0))
                        .text_color(rgb(INK_PRIMARY))
                        .selectable(true),
                ),
        );
    }

    container
}

fn parse_industry_primer(raw: &str) -> ParsedIndustryPrimer {
    let mut parsed = ParsedIndustryPrimer::default();
    let mut current_heading: Option<String> = None;
    let mut current_lines: Vec<String> = Vec::new();
    let mut in_preamble = true;

    let mut sec_seen = HashSet::new();
    let mut web_seen = HashSet::new();

    for line in raw.lines() {
        let trimmed = line.trim_end();
        if in_preamble && parsed.title.is_empty() && trimmed.starts_with("# ") {
            parsed.title = trimmed.trim_start_matches("# ").trim().to_owned();
            continue;
        }
        if let Some(heading) = trimmed.strip_prefix("## ") {
            in_preamble = false;
            if let Some(prev) = current_heading.replace(heading.trim().to_owned()) {
                flush_primer_section(
                    &mut parsed,
                    prev,
                    std::mem::take(&mut current_lines),
                    &mut sec_seen,
                    &mut web_seen,
                );
            }
            continue;
        }
        if in_preamble {
            if let Some(rest) = trimmed.trim().strip_prefix("- **")
                && let Some((k, v)) = rest.split_once("**:")
            {
                parsed
                    .metadata
                    .push((k.trim().to_owned(), v.trim().trim_matches('`').to_owned()));
            }
        } else {
            current_lines.push(trimmed.to_owned());
        }
    }

    if let Some(last) = current_heading {
        flush_primer_section(
            &mut parsed,
            last,
            current_lines,
            &mut sec_seen,
            &mut web_seen,
        );
    }

    extract_inline_citations(
        raw,
        &mut parsed.sec_citations,
        &mut parsed.web_citations,
        &mut sec_seen,
        &mut web_seen,
    );
    parsed
}

fn flush_primer_section(
    parsed: &mut ParsedIndustryPrimer,
    heading: String,
    lines: Vec<String>,
    sec_seen: &mut HashSet<String>,
    web_seen: &mut HashSet<String>,
) {
    let body = lines.join("\n").trim().to_owned();
    let lower = heading.to_ascii_lowercase();

    if lower.starts_with("human notes") {
        let cleaned: Vec<&str> = body
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("<!--"))
            .collect();
        if !cleaned.is_empty() {
            parsed.human_notes_readonly = Some(cleaned.join("\n"));
        }
        return;
    }

    if lower.contains("evidence sources") {
        enum BucketKind {
            None,
            Sec,
            Web,
        }
        let mut kind = BucketKind::None;
        for line in body.lines() {
            let t = line.trim();
            let tl = t.to_ascii_lowercase();
            if t.starts_with("### ") {
                if tl.contains("sec") || tl.contains("10-k") {
                    kind = BucketKind::Sec;
                } else if tl.contains("web") || tl.contains("外部") {
                    kind = BucketKind::Web;
                } else {
                    kind = BucketKind::None;
                }
                continue;
            }
            if let Some(item) = t.strip_prefix("- ") {
                let clean = item.trim().trim_matches('`').to_owned();
                if clean.is_empty() || (clean.starts_with('_') && clean.ends_with('_')) {
                    continue;
                }
                match kind {
                    BucketKind::Sec => {
                        if sec_seen.insert(clean.clone()) {
                            parsed.sec_citations.push(clean);
                        }
                    }
                    BucketKind::Web => {
                        if web_seen.insert(clean.clone()) {
                            parsed.web_citations.push(clean);
                        }
                    }
                    BucketKind::None => {}
                }
            }
        }
        return;
    }

    parsed.sections.push(PrimerSection { heading, body });
}

fn extract_inline_citations(
    raw: &str,
    sec_out: &mut Vec<String>,
    web_out: &mut Vec<String>,
    sec_seen: &mut HashSet<String>,
    web_seen: &mut HashSet<String>,
) {
    let mut idx = 0usize;
    while let Some(open) = raw[idx..].find('[') {
        let abs_open = idx + open;
        let rest = &raw[abs_open + 1..];
        if let Some(close) = rest.find(']') {
            let inner = rest[..close].trim();
            let lower = inner.to_ascii_lowercase();
            if lower.starts_with("sec 10-k:") || lower.starts_with("sec:") {
                let formatted = format!("[{inner}]");
                if sec_seen.insert(formatted.clone()) {
                    sec_out.push(formatted);
                }
            } else if lower.starts_with("web:") {
                let formatted = format!("[{inner}]");
                if web_seen.insert(formatted.clone()) {
                    web_out.push(formatted);
                }
            }
            idx = abs_open + 1 + close + 1;
        } else {
            break;
        }
    }
}

// ── 4-Lens Artifact Streaming & Unified Alan Canvas Handoff ──────────────────

pub(super) fn render_4lens_research_card(store: AppStore, profile: &IndustryProfile) -> View {
    let slug = profile.slug.clone();
    let slug_alan = slug.clone();
    let slug_feynman = slug.clone();

    obsidian_card()
        .w_full()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(render_4lens_live_section(store, slug))
        .child(
            view()
                .w_full()
                .pt(px(12.0))
                .border_t_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(move || {
                        store
                            .lang
                            .get()
                            .t(
                                "Alan 行业讨论与 3 轮费曼答辩已统一接入右侧 Alan 画布（支持分栏 / 全屏沉浸）。",
                                "Industry Alan discussion & 3-round Feynman defense live in the unified Alan Canvas (Split / Immersive).",
                            )
                            .to_owned()
                    })
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_MUTED)),
                )
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(action_button(
                            move || {
                                store
                                    .lang
                                    .get()
                                    .t("打开 Alan 讨论", "Open Alan Discussion")
                                    .to_owned()
                            },
                            false,
                            move || {
                                animate_shell_spring();
                                store.open_alan_for_scope(
                                    AlanScope::Industry(slug_alan.clone()),
                                    AlanCanvasTab::Interrogate,
                                );
                            },
                        ))
                        .child(action_button(
                            move || {
                                store
                                    .lang
                                    .get()
                                    .t("开启费曼答辩", "Start Feynman Defense")
                                    .to_owned()
                            },
                            true,
                            move || {
                                animate_shell_spring();
                                store.open_alan_for_scope(
                                    AlanScope::Industry(slug_feynman.clone()),
                                    AlanCanvasTab::Feynman,
                                );
                            },
                        )),
                ),
        )
}

fn render_4lens_live_section(store: AppStore, slug: String) -> View {
    let perspectives = IndustryPerspective::all();

    view()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(move || {
                        store
                            .lang
                            .get()
                            .t(
                                "Alan 4 视角行业深研进度",
                                "Alan 4-Lens Industry Deep Research Streams",
                            )
                            .to_owned()
                    })
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_SM))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(INK_HERO)),
                )
                .child(dynamic(move || {
                    let l = store.lang.get();
                    let running = store.industry_research_running.get()
                        && store.industry_research_slug.get().as_deref() == Some(slug.as_str());
                    let budget_blocked = store.deep_research_budget_blocked.get().or_else(|| {
                        store.notice.with(|n| {
                            n.as_ref()
                                .filter(|(msg, is_err)| {
                                    *is_err && (msg.contains("预算") || msg.contains("budget"))
                                })
                                .map(|(msg, _)| msg.clone())
                        })
                    });
                    if let Some(reason) = budget_blocked {
                        badge_pill(
                            format!("{}: {reason}", l.t("预算拦截", "Budget Blocked")),
                            CORAL_FG,
                            CORAL_BG,
                            CORAL_BORDER,
                        )
                        .into_element()
                    } else if running {
                        badge_pill(
                            l.t("4 视角并行运行中", "4 Lenses Streaming").to_owned(),
                            VIOLET_FG,
                            VIOLET_BG,
                            VIOLET_BORDER,
                        )
                        .into_element()
                    } else {
                        badge_pill(
                            l.t("就绪", "Ready").to_owned(),
                            SLATE_FG,
                            SLATE_BG,
                            SLATE_BORDER,
                        )
                        .into_element()
                    }
                })),
        )
        .child(dynamic(move || {
            let l = store.lang.get();
            let live_map = store.industry_live_perspectives.get();
            let running = store.industry_research_running.get();
            let has_primer = store
                .industry_primer_md
                .with(|m| m.as_ref().is_some_and(|s| !s.trim().is_empty()));

            view()
                .w_full()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(8.0))
                .children(perspectives.into_iter().map(|p| {
                    let pid = p.id();
                    let title = match (l, p) {
                        (UiLang::En, IndustryPerspective::ValueChain) => {
                            "Value Chain & Profit Pool"
                        }
                        (UiLang::En, IndustryPerspective::BusinessModelMoat) => {
                            "Business Model & Moats"
                        }
                        (UiLang::En, IndustryPerspective::FailureModes) => "Failure Modes & Traps",
                        (UiLang::En, IndustryPerspective::ValuationKpis) => {
                            "Valuation Anchor & KPIs"
                        }
                        (UiLang::Zh, _) => p.title_cn(),
                    };
                    let stream_opt = live_map.get(pid).cloned();
                    let (st_label, fg, bg, br) = match stream_opt.as_deref() {
                        Some(txt) if running && !txt.is_empty() => (
                            l.t("流式输出中", "Streaming"),
                            VIOLET_FG,
                            VIOLET_BG,
                            VIOLET_BORDER,
                        ),
                        Some(_) if running => {
                            (l.t("启动中…", "Starting…"), SKY_FG, SKY_BG, SKY_BORDER)
                        }
                        Some(_) => (
                            l.t("已完成", "Completed"),
                            EMERALD_FG,
                            EMERALD_BG,
                            EMERALD_BORDER,
                        ),
                        None if has_primer => (
                            l.t("已写入活手册", "In Primer"),
                            EMERALD_FG,
                            EMERALD_BG,
                            EMERALD_BORDER,
                        ),
                        None => (l.t("待命", "Pending"), SLATE_FG, SLATE_BG, SLATE_BORDER),
                    };

                    let preview =
                        stream_opt
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| {
                                if has_primer {
                                    l.t(
                                        "详见上方行业活手册对应章节",
                                        "See Living Industry Primer above",
                                    )
                                    .to_owned()
                                } else {
                                    l.t("等待启动 4 视角深研…", "Awaiting 4-lens research run…")
                                        .to_owned()
                                }
                            });

                    view()
                        .flex_1()
                        .min_w(px(260.0))
                        .p(px(10.0))
                        .rounded_sm()
                        .bg(rgb(BG_WELL))
                        .border_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            view()
                                .w_full()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    text(title)
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_XS))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(INK_HERO)),
                                )
                                .child(badge_pill(st_label, fg, bg, br)),
                        )
                        .child(
                            text(preview)
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_2XS))
                                .line_height(px(16.0))
                                .text_color(rgb(INK_SECONDARY))
                                .number_of_lines(4),
                        )
                }))
                .into_element()
        }))
}
