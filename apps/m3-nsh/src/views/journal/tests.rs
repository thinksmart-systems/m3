use super::*;
use m3_core::model::PaperPosition;
use m3_core::store::{self, WorkspacePaths};
use nsh_core::element::Root;
use nsh_core::{ApproxTextEngine, Core, MountItem};

#[derive(Clone, PartialEq, Props)]
struct LedgerProps {
    path: Prop<SharedString>,
    submit: Prop<bool>,
}

#[component]
fn Ledger(props: LedgerProps) -> impl IntoElement {
    let paths = WorkspacePaths::from_root(props.path.get().to_string().into());
    let store = AppStore::new(paths);
    store.lang.set(UiLang::En);
    if props.submit.get() {
        store.open_journal_form(Some("MISS"));
        store.journal_draft_action.set(JournalAction::PaperBuy);
        store.journal_draft_shares.set("17".into());
        store.journal_draft_note.set("Review next quarter".into());
        store.submit_journal_entry();
    }
    journal_view(store)
}

fn ledger_text(paths: &WorkspacePaths, submit: bool) -> Vec<String> {
    let mut core = Core::new(ApproxTextEngine, size(px(1380.0), px(880.0)));
    let path = paths.repo_root.display().to_string();
    core.mount_root(&Root::new::<Ledger>(move || LedgerProps {
        path: path.clone().into(),
        submit: submit.into(),
    }));
    core.commit()
        .unwrap()
        .items
        .into_iter()
        .filter_map(|item| match item {
            MountItem::Text { text, .. } => Some(text.text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn journal_intent_preserves_balances_and_only_fresh_quotes_restore_totals() {
    let root = std::env::temp_dir().join(format!(
        "m3_journal_marks_{}_{}",
        std::process::id(),
        now_ms()
    ));
    let paths = WorkspacePaths::from_root(
        m3_core::app_config::ensure_initialized_workspace(&root).unwrap(),
    );
    let mut journal = store::load_journal(&paths).unwrap();
    journal.starting_cash = Decimal::from(100);
    journal.cash_balance = Decimal::from(60);
    for ticker in ["MISS", "OLD"] {
        journal.positions.push(PaperPosition {
            ticker: ticker.into(),
            shares: Decimal::TWO,
            avg_cost: Decimal::TEN,
            opened_at: "2025-01-01".into(),
        });
    }
    store::save_journal(&paths, &journal).unwrap();
    store::apply_feynman_sign_off(
        &paths,
        "MISS",
        "Verified thesis".into(),
        vec!["Operating margin < 10%".into()],
        "2026-12-21".into(),
    )
    .unwrap();
    let now = now_ms();
    let save_quote = |ticker: &str, time| {
        store::write_json_atomic(
            &paths.price_path(ticker),
            &PriceSnapshot {
                schema_version: 1,
                symbol: ticker.into(),
                price: Decimal::new(1250, 2),
                previous_close: None,
                currency: "USD".into(),
                exchange: "NYSE".into(),
                market_time_ms: Some(time),
                fetched_at_ms: now,
                source_url: String::new(),
            },
        )
        .unwrap();
    };
    save_quote("OLD", now - 11 * 86_400_000);
    let texts = ledger_text(&paths, true);
    let saved = store::load_journal(&paths).unwrap();
    assert_eq!(saved.entries.len(), 1);
    assert_eq!(saved.entries[0].shares, Some(Decimal::from(17)));
    assert_eq!(saved.cash_balance, journal.cash_balance);
    assert_eq!(saved.positions.len(), 2);
    assert!(saved.positions.iter().all(|p| p.shares == Decimal::TWO));
    for expected in [
        "Decision Intent (Not Executed)",
        "Not Executed · 17",
        "Executed Paper Holdings",
        "$60.00",
        "Missing",
        "Stale",
        "Incomplete / $100.00",
        "Unavailable",
    ] {
        assert!(
            texts.iter().any(|t| t == expected),
            "{expected} absent from {texts:?}"
        );
    }
    assert!(
        !texts
            .iter()
            .any(|t| t.contains("$20.00") || t.contains("0.00%") || t.contains("$12.50"))
    );

    save_quote("MISS", now);
    save_quote("OLD", now);
    let refreshed = ledger_text(&paths, false);
    assert!(
        refreshed.iter().any(|t| t == "$110.00 / $100.00"),
        "{refreshed:?}"
    );
    assert!(refreshed.iter().any(|t| t == "+10.00%"));
    assert!(refreshed.iter().any(|t| t == "$25.00"));
    assert!(!refreshed.iter().any(|t| t.contains("Incomplete")));
    std::fs::remove_dir_all(root).unwrap();
}
