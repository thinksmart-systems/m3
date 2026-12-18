#![deny(clippy::float_arithmetic)]

//! D5 is an independent, buy-only USD paper account. Historical fills never depend
//! on today's eligibility, quotes or decision journal during reconciliation.

use crate::{
    Currency, DomainTypeError, Money, Ticker, WorkspacePaths, market,
    model::serde_decimal,
    store, understanding,
    valuation_plan::{self, PlanQuote},
};
use anyhow::{Context, Result, ensure};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, OpenOptions},
    path::{Component, Path},
};

pub const SCOPE_NOTE: &str = "D5: first simulated buy and cash/position reconciliation only. Dividends, splits, sells, delistings and cross-period attribution remain future P8 slices.";

#[derive(Debug, Clone)]
pub struct PaperBuyRequest {
    pub ticker: Ticker,
    pub shares: Decimal,
    pub price: Decimal,
    pub fee: Decimal,
    pub quote_date: String,
    pub idempotency_key: String,
    pub missed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuyFill {
    pub idempotency_key: String,
    pub ticker: Ticker,
    #[serde(with = "serde_decimal")]
    pub shares: Decimal,
    #[serde(with = "serde_decimal")]
    pub price: Decimal,
    #[serde(with = "serde_decimal")]
    pub fee: Decimal,
    #[serde(with = "serde_decimal")]
    pub buy_notional: Decimal,
    pub quote_date: String,
    pub quote_timestamp_ms: u64,
    pub execution_timestamp_ms: u64,
    pub plan_created_at_ms: u64,
    pub plan_version: u64,
    pub judgment_version: u64,
    #[serde(with = "serde_decimal")]
    pub willing_price: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct PaperPosition {
    #[serde(with = "serde_decimal")]
    pub shares: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaperLedger {
    pub schema_version: u32,
    pub currency: String,
    #[serde(with = "serde_decimal")]
    pub initial_cash: Decimal,
    #[serde(with = "serde_decimal")]
    pub current_cash: Decimal,
    pub positions: BTreeMap<Ticker, PaperPosition>,
    pub fills: Vec<BuyFill>,
}

#[derive(Debug, Serialize)]
pub struct PaperBuyResult {
    pub fill: BuyFill,
    pub duplicate: bool,
    #[serde(with = "serde_decimal")]
    pub current_cash: Decimal,
}

// Decimal checked operations can still round to fit a 96-bit mantissa or scale 28.
// Fail closed if the operation lost scale, including for sub-cent fees.
fn exact(value: Option<Decimal>, scale: u32) -> Result<Decimal> {
    value
        .filter(|v| v.scale() == scale)
        .map(|v| v.normalize())
        .context("paper ledger decimal overflow or precision loss")
}

fn add(a: Decimal, b: Decimal) -> Result<Decimal> {
    exact(a.checked_add(b), a.scale().max(b.scale()))
}

fn notional(shares: Decimal, price: Decimal) -> Result<Decimal> {
    ensure!(
        shares > Decimal::ZERO && price > Decimal::ZERO,
        "shares and price must be positive"
    );
    exact(shares.checked_mul(price), shares.scale() + price.scale())
}

impl PaperLedger {
    /// Returns the validated [`Currency`] of this paper ledger.
    pub fn parsed_currency(&self) -> std::result::Result<Currency, DomainTypeError> {
        Currency::parse(&self.currency)
    }

    /// Returns the currency-tagged opening cash balance.
    pub fn initial_cash_money(&self) -> std::result::Result<Money, DomainTypeError> {
        Ok(Money::new(self.initial_cash, self.parsed_currency()?))
    }

    /// Returns the currency-tagged current cash balance.
    pub fn current_cash_money(&self) -> std::result::Result<Money, DomainTypeError> {
        Ok(Money::new(self.current_cash, self.parsed_currency()?))
    }

    /// Computes total capital deployed across all fills (`notional + fee`) using currency-safe [`Money`].
    pub fn total_spent_money(&self) -> std::result::Result<Money, DomainTypeError> {
        let ccy = self.parsed_currency()?;
        let mut spent = Money::new(Decimal::ZERO, ccy.clone());
        for fill in &self.fills {
            let notional_m = Money::new(fill.buy_notional, ccy.clone());
            let fee_m = Money::new(fill.fee, ccy.clone());
            let fill_total = notional_m.checked_add(&fee_m)?;
            spent = spent.checked_add(&fill_total)?;
        }
        Ok(spent)
    }

    /// Reconciles remaining cash (`initial_cash - total_spent`) using currency-safe [`Money`].
    pub fn checked_reconciled_cash_money(&self) -> std::result::Result<Money, DomainTypeError> {
        let initial = self.initial_cash_money()?;
        let spent = self.total_spent_money()?;
        initial.checked_sub(&spent)
    }

    // Replay from the opening balance. No current market data or owner records
    // participate: a revocation can block new buys but can never sell a position.
    fn verify(&self) -> Result<()> {
        ensure!(
            self.schema_version == 1 && self.currency == "USD" && self.initial_cash > Decimal::ZERO,
            "invalid paper account"
        );
        let mut keys = HashSet::new();
        let mut positions = BTreeMap::<Ticker, PaperPosition>::new();
        let mut spent = Decimal::ZERO;
        for fill in &self.fills {
            ensure!(
                !fill.idempotency_key.trim().is_empty() && keys.insert(&fill.idempotency_key),
                "invalid or duplicate idempotency_key"
            );
            ensure!(
                fill.plan_version > 0
                    && fill.judgment_version > 0
                    && fill.price <= fill.willing_price
                    && fill.fee >= Decimal::ZERO
                    && fill.buy_notional == notional(fill.shares, fill.price)?,
                "invalid paper buy"
            );
            let session = market::trade_date_from_symbol_and_market_time(
                fill.ticker.as_str(),
                Some(fill.quote_timestamp_ms),
            );
            ensure!(
                fill.plan_created_at_ms > 0
                    && fill.plan_created_at_ms <= fill.quote_timestamp_ms
                    && fill.quote_timestamp_ms <= fill.execution_timestamp_ms
                    && fill.execution_timestamp_ms - fill.quote_timestamp_ms
                        <= market::MAX_QUOTE_SESSION_AGE_MS
                    && session.as_ref() == Some(&fill.quote_date),
                "invalid fill session"
            );
            spent = add(spent, add(fill.buy_notional, fill.fee)?)?;
            let position = positions.entry(fill.ticker.clone()).or_default();
            position.shares = add(position.shares, fill.shares)?;
        }
        ensure!(
            spent <= self.initial_cash && add(self.initial_cash, -spent)? == self.current_cash,
            "cash reconciliation failed"
        );
        ensure!(
            positions == self.positions,
            "position reconciliation failed"
        );
        Ok(())
    }

    fn read(path: &Path) -> Result<Self> {
        let ledger: Self = store::read_json(path)?;
        ledger.verify()?;
        Ok(ledger)
    }

    fn save(&self, path: &Path) -> Result<()> {
        self.verify()?;
        store::write_json_atomic(path, self)
    }
}

fn guard(paths: &WorkspacePaths, path: &Path) -> Result<()> {
    let rel = path.strip_prefix(&paths.repo_root)?;
    ensure!(
        rel.components().all(|c| matches!(c, Component::Normal(_))),
        "invalid paper ledger path"
    );
    valuation_plan::check_no_symlink_components(&paths.repo_root, rel)
}

fn locked<T>(paths: &WorkspacePaths, operation: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
    ensure!(
        paths.workbench_dir == paths.repo_root.join("workbench")
            && paths.data_dir == paths.repo_root.join("data/munger")
            && !paths
                .repo_root
                .components()
                .any(|c| c == Component::ParentDir)
            && !paths.repo_root.is_symlink(),
        "invalid paper ledger workspace"
    );
    let dir = &paths.workbench_dir;
    let lock_path = dir.join(".paper_ledger.lock");
    guard(paths, &lock_path)?;
    fs::create_dir_all(dir)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)?;
    lock.lock().context("lock paper ledger")?;
    let path = dir.join("paper_ledger.json");
    guard(paths, &path)?;
    operation(&path)
}

pub fn init_paper_ledger(paths: &WorkspacePaths, cash: Decimal) -> Result<PaperLedger> {
    locked(paths, |path| {
        ensure!(!path.try_exists()?, "paper ledger already initialized");
        let ledger = PaperLedger {
            schema_version: 1,
            currency: "USD".into(),
            initial_cash: cash.normalize(),
            current_cash: cash.normalize(),
            positions: BTreeMap::new(),
            fills: Vec::new(),
        };
        ledger.save(path)?;
        Ok(ledger)
    })
}

pub fn reconcile_paper_ledger(paths: &WorkspacePaths) -> Result<PaperLedger> {
    locked(paths, PaperLedger::read)
}

fn eligible_fill(paths: &WorkspacePaths, req: &PaperBuyRequest) -> Result<BuyFill> {
    let ticker = req.ticker.as_str();
    let record = understanding::load_understanding(paths, ticker)?
        .filter(understanding::is_owner_eligible)
        .context("IneligibleUnderstanding")?;
    ensure!(
        record.history.last().is_some_and(|judgment| {
            judgment.ticker == ticker && judgment.revoked_at_ms.is_none()
        }),
        "IneligibleUnderstanding"
    );
    let history =
        valuation_plan::load_valuation_history(paths, ticker)?.context("missing valuation plan")?;
    let plan = history
        .versions
        .last()
        .filter(|p| p.version == history.current_version)
        .context("invalid current valuation plan")?;
    let quote = PlanQuote::load(paths, ticker);
    let now = store::now_ms();
    let created_date =
        market::trade_date_from_symbol_and_market_time(ticker, Some(plan.created_at_ms))
            .context("missing plan date")?;
    ensure!(
        !req.missed && now >= plan.created_at_ms && req.quote_date >= created_date,
        "NoRetroactiveFill"
    );
    let status = valuation_plan::evaluate_plan_status(plan, Some(&record), &quote, now)?;
    let PlanQuote::Cached(snapshot) = quote else {
        anyhow::bail!("missing market quote")
    };
    let timestamp = status
        .quote_timestamp_ms
        .context("missing quote timestamp")?;
    ensure!(timestamp >= plan.created_at_ms, "NoRetroactiveFill");
    ensure!(
        status.quote_fresh == Some(true)
            && timestamp <= now
            && snapshot.schema_version == 1
            && snapshot.currency == "USD"
            && snapshot.price == req.price
            && market::trade_date_from_snapshot(&snapshot).as_ref() == Some(&req.quote_date),
        "stale or mismatched USD quote"
    );
    ensure!(
        status.investment_eligible,
        "ineligible valuation plan: {:?}",
        status.validity_reason
    );
    let shares = req.shares.normalize();
    let price = req.price.normalize();
    Ok(BuyFill {
        ticker: req.ticker.clone(),
        idempotency_key: req.idempotency_key.clone(),
        shares,
        price,
        fee: req.fee.normalize(),
        buy_notional: notional(shares, price)?,
        quote_date: req.quote_date.clone(),
        quote_timestamp_ms: timestamp,
        execution_timestamp_ms: now,
        plan_created_at_ms: plan.created_at_ms,
        plan_version: status.plan_version,
        judgment_version: status.linked_judgment_version.context("unlinked plan")?,
        willing_price: plan
            .waiting_plan
            .willing_price
            .context("missing willing price")?,
    })
}

pub fn buy_paper(paths: &WorkspacePaths, req: &PaperBuyRequest) -> Result<PaperBuyResult> {
    locked(paths, |path| {
        let mut ledger = PaperLedger::read(path)?;
        if let Some(fill) = ledger
            .fills
            .iter()
            .find(|f| f.idempotency_key == req.idempotency_key)
        {
            return Ok(PaperBuyResult {
                fill: fill.clone(),
                duplicate: true,
                current_cash: ledger.current_cash,
            });
        }
        ensure!(
            !req.idempotency_key.trim().is_empty(),
            "empty idempotency_key"
        );
        ensure!(req.fee >= Decimal::ZERO, "fee must be nonnegative");
        guard(
            paths,
            &understanding::understanding_dir(paths).join(".understanding.lock"),
        )?;
        guard(
            paths,
            &valuation_plan::valuation_plans_dir(paths).join(".store.lock"),
        )?;
        guard(paths, &paths.price_path(req.ticker.as_str()))?;
        // Hold both writers out until the atomic commit. Confirmation and
        // revocation release the understanding lock before pausing a plan.
        understanding::with_understanding_write_lock(paths, || {
            valuation_plan::with_valuation_lock(paths, || {
                let fill = eligible_fill(paths, req)?;
                let debit = add(fill.buy_notional, fill.fee)?;
                ensure!(debit <= ledger.current_cash, "InsufficientCash");
                ledger.current_cash = add(ledger.current_cash, -debit)?;
                let position = ledger.positions.entry(fill.ticker.clone()).or_default();
                position.shares = add(position.shares, fill.shares)?;
                ledger.fills.push(fill.clone());
                ledger.save(path)?;
                Ok(PaperBuyResult {
                    fill,
                    duplicate: false,
                    current_cash: ledger.current_cash,
                })
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::PriceSnapshot,
        understanding::{
            ConfirmUnderstandingRequest, JudgmentOrigin, OwnershipWillingness, UnderstandingLevel,
        },
        valuation_plan::{OwnerWaitingPlan, SaveValuationPlanRequest},
    };
    use std::sync::Barrier;

    struct Fixture(WorkspacePaths);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.repo_root);
        }
    }

    fn fixture() -> Result<(Fixture, PaperBuyRequest)> {
        let path = store::atomic_temp_path(&std::env::temp_dir().join("m3-d5"));
        fs::create_dir(&path)?;
        let fixture = Fixture(WorkspacePaths::from_root(path));
        let paths = &fixture.0;
        init_paper_ledger(paths, Decimal::new(3702, 2))?;
        understanding::confirm_understanding(
            paths,
            &ConfirmUnderstandingRequest {
                ticker: "QHMS".into(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: Default::default(),
                change_summary: "test fixture".into(),
                evidence_snapshot_id: None,
            },
        )?;
        let price = Decimal::new(1234, 2);
        valuation_plan::save_valuation_plan(
            paths,
            &SaveValuationPlanRequest {
                ticker: "QHMS".into(),
                expected_version: 0,
                scenarios: vec![],
                formula_description: None,
                waiting_plan: OwnerWaitingPlan {
                    linked_judgment_version: Some(1),
                    willing_price: Some(price),
                    ..Default::default()
                },
            },
        )?;
        let now = store::now_ms();
        let quote = PriceSnapshot {
            schema_version: 1,
            symbol: "QHMS".into(),
            price,
            previous_close: None,
            currency: "USD".into(),
            exchange: "TEST".into(),
            market_time_ms: Some(now),
            fetched_at_ms: now,
            source_url: "fixture".into(),
        };
        store::write_json_atomic(&paths.price_path("QHMS"), &quote)?;
        let request = PaperBuyRequest {
            ticker: Ticker::parse("qhms")?,
            shares: Decimal::new(15, 1),
            price,
            fee: Decimal::new(5, 3),
            quote_date: market::trade_date_from_snapshot(&quote).unwrap(),
            idempotency_key: "event-1".into(),
            missed: false,
        };
        Ok((fixture, request))
    }

    #[test]
    fn exact_fractional_buys_reconcile_after_reopening_and_detect_tampering() -> Result<()> {
        let (ws, mut req) = fixture()?;
        let paths = &ws.0;
        let first = buy_paper(paths, &req)?;
        assert_eq!(first.fill.buy_notional, Decimal::new(1851, 2));
        assert_eq!(first.current_cash, Decimal::new(18505, 3));
        req.idempotency_key = "second".into();
        req.fee = Decimal::ZERO;
        req.shares = Decimal::ONE;
        buy_paper(paths, &req)?;
        let ledger = reconcile_paper_ledger(&WorkspacePaths::from_root(paths.repo_root.clone()))?;
        assert_eq!(ledger.current_cash, Decimal::new(6165, 3));
        assert_eq!(ledger.positions[&req.ticker].shares, Decimal::new(25, 1));
        assert_eq!(ledger.fills.len(), 2);
        assert!(init_paper_ledger(paths, Decimal::ONE).is_err());

        let path = paths.workbench_dir.join("paper_ledger.json");
        let mut corrupt = ledger.clone();
        corrupt.current_cash = Decimal::ZERO;
        store::write_json_atomic(&path, &corrupt)?;
        assert!(reconcile_paper_ledger(paths).is_err());
        assert!(buy_paper(paths, &req).is_err());
        let mut corrupt = ledger;
        corrupt.positions.clear();
        store::write_json_atomic(&path, &corrupt)?;
        assert!(reconcile_paper_ledger(paths).is_err());
        Ok(())
    }

    #[test]
    fn competing_buys_cannot_spend_the_same_cash_even_when_only_fees_exceed_it() -> Result<()> {
        let (ws, req) = fixture()?;
        let start = Barrier::new(2);
        let mut results = std::thread::scope(|scope| {
            let handles = ["one", "two"].map(|key| {
                let mut order = req.clone();
                order.idempotency_key = key.into();
                let paths = &ws.0;
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    buy_paper(paths, &order)
                })
            });
            handles.map(|handle| handle.join().unwrap())
        });
        results.sort_by_key(Result::is_err);
        let [success, failure] = results;
        assert!(!success?.duplicate);
        assert_eq!(failure.unwrap_err().to_string(), "InsufficientCash");
        let ledger = reconcile_paper_ledger(&ws.0)?;
        assert_eq!(ledger.current_cash, Decimal::new(18505, 3));
        assert_eq!(ledger.fills.len(), 1);
        Ok(())
    }

    #[test]
    fn duplicate_returns_existing_fill_even_after_revocation_which_only_blocks_new_buys()
    -> Result<()> {
        let (ws, mut req) = fixture()?;
        let first = buy_paper(&ws.0, &req)?;
        let before = reconcile_paper_ledger(&ws.0)?;
        understanding::revoke_understanding(
            &ws.0,
            "QHMS",
            1,
            JudgmentOrigin::HumanDirect,
            "test withdrawal",
        )?;
        let retry = buy_paper(&ws.0, &req)?;
        assert!(retry.duplicate);
        assert_eq!(retry.fill, first.fill);
        req.idempotency_key = "new".into();
        req.shares = Decimal::ONE;
        assert_eq!(
            buy_paper(&ws.0, &req).unwrap_err().to_string(),
            "IneligibleUnderstanding"
        );
        assert_eq!(reconcile_paper_ledger(&ws.0)?, before);
        assert_eq!(before.fills.len(), 1);
        assert_eq!(before.positions[&req.ticker].shares, Decimal::new(15, 1));
        Ok(())
    }

    #[test]
    fn never_backfills_pre_plan_or_missed_quotes() -> Result<()> {
        let (ws, req) = fixture()?;
        let paths = &ws.0;
        let rejected = |r: &PaperBuyRequest| {
            assert_eq!(
                buy_paper(paths, r).unwrap_err().to_string(),
                "NoRetroactiveFill"
            )
        };
        rejected(&PaperBuyRequest {
            missed: true,
            ..req.clone()
        });
        rejected(&PaperBuyRequest {
            quote_date: "1999-01-01".into(),
            ..req.clone()
        });
        let path = valuation_plan::valuation_plan_path(paths, "QHMS")?;
        let mut history = valuation_plan::load_valuation_history(paths, "QHMS")?.unwrap();
        history.versions[0].created_at_ms = store::now_ms() + 60_000;
        store::write_json_atomic(&path, &history)?;
        rejected(&req);
        assert!(reconcile_paper_ledger(paths)?.fills.is_empty());
        Ok(())
    }

    #[test]
    fn requires_the_ticker_owners_active_direct_confirmation() -> Result<()> {
        use understanding::JudgmentStatus;
        let (ws, req) = fixture()?;
        let path = understanding::understanding_path(&ws.0, "QHMS")?;
        let original = understanding::load_understanding(&ws.0, "QHMS")?.unwrap();
        for change in 0..6 {
            let mut record = original.clone();
            let judgment = &mut record.history[0];
            match change {
                0 => judgment.origin = JudgmentOrigin::AiDraft,
                1 => judgment.status = JudgmentStatus::Draft,
                2 => judgment.understanding = UnderstandingLevel::NotYet,
                3 => judgment.willing_to_own = OwnershipWillingness::No,
                4 => judgment.confirmed_at_ms = None,
                _ => judgment.ticker = "OTHER".into(),
            }
            store::write_json_atomic(&path, &record)?;
            assert_eq!(
                buy_paper(&ws.0, &req).unwrap_err().to_string(),
                "IneligibleUnderstanding"
            );
        }
        assert!(reconcile_paper_ledger(&ws.0)?.fills.is_empty());
        Ok(())
    }

    #[test]
    fn unlinked_expired_paused_alert_only_and_above_willing_plans_fail_closed() -> Result<()> {
        let (ws, req) = fixture()?;
        let paths = &ws.0;
        let path = valuation_plan::valuation_plan_path(paths, "QHMS")?;
        let mut history = valuation_plan::load_valuation_history(paths, "QHMS")?.unwrap();
        let valid = history.versions[0].waiting_plan.clone();
        for plan in [
            OwnerWaitingPlan {
                linked_judgment_version: None,
                ..valid.clone()
            },
            OwnerWaitingPlan {
                expires_at_ms: Some(1),
                ..valid.clone()
            },
            OwnerWaitingPlan {
                needs_review: true,
                ..valid.clone()
            },
            OwnerWaitingPlan {
                willing_price: None,
                ..valid.clone()
            },
            OwnerWaitingPlan {
                willing_price: None,
                alert_price: Some(req.price),
                ..valid.clone()
            },
            OwnerWaitingPlan {
                willing_price: Some(Decimal::ONE),
                ..valid
            },
        ] {
            history.versions[0].waiting_plan = plan;
            store::write_json_atomic(&path, &history)?;
            assert!(buy_paper(paths, &req).is_err());
        }
        assert!(reconcile_paper_ledger(paths)?.fills.is_empty());
        Ok(())
    }

    #[test]
    fn stale_missing_future_or_mismatched_quotes_cannot_fund_a_buy() -> Result<()> {
        let (ws, req) = fixture()?;
        let paths = &ws.0;
        let path = paths.price_path("QHMS");
        let mut quote: PriceSnapshot = store::read_json(&path)?;
        assert!(
            buy_paper(
                paths,
                &PaperBuyRequest {
                    price: Decimal::ONE,
                    ..req.clone()
                }
            )
            .is_err()
        );
        assert!(
            buy_paper(
                paths,
                &PaperBuyRequest {
                    quote_date: "2999-12-31".into(),
                    ..req.clone()
                }
            )
            .is_err()
        );
        let old = store::now_ms() - market::MAX_QUOTE_SESSION_AGE_MS - 1;
        let mut history = valuation_plan::load_valuation_history(paths, "QHMS")?.unwrap();
        history.versions[0].created_at_ms = old - 1;
        store::write_json_atomic(
            &valuation_plan::valuation_plan_path(paths, "QHMS")?,
            &history,
        )?;
        for time in [Some(old), Some(store::now_ms() + 60_000), None] {
            quote.market_time_ms = time;
            store::write_json_atomic(&path, &quote)?;
            let date =
                market::trade_date_from_snapshot(&quote).unwrap_or_else(|| req.quote_date.clone());
            assert!(
                buy_paper(
                    paths,
                    &PaperBuyRequest {
                        quote_date: date,
                        ..req.clone()
                    }
                )
                .is_err()
            );
        }
        fs::remove_file(path)?;
        assert!(buy_paper(paths, &req).is_err());
        assert!(reconcile_paper_ledger(paths)?.fills.is_empty());
        Ok(())
    }

    #[test]
    fn precision_loss_does_not_create_a_free_position() -> Result<()> {
        let (ws, mut req) = fixture()?;
        req.shares = Decimal::new(1, 28);
        req.fee = Decimal::ZERO;
        assert!(buy_paper(&ws.0, &req).is_err());
        assert!(reconcile_paper_ledger(&ws.0)?.positions.is_empty());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinked_ledger_lock_workbench_and_traversal() -> Result<()> {
        use std::os::unix::fs::symlink;
        let (ws, _) = fixture()?;
        let paths = &ws.0;
        for name in ["paper_ledger.json", ".paper_ledger.lock"] {
            let path = paths.workbench_dir.join(name);
            let dest = paths.repo_root.join(name);
            fs::rename(&path, &dest)?;
            symlink(&dest, &path)?;
            assert!(reconcile_paper_ledger(paths).is_err());
            fs::remove_file(&path)?;
            fs::rename(dest, path)?;
        }
        let other = paths.repo_root.join("other");
        fs::rename(&paths.workbench_dir, &other)?;
        symlink(&other, &paths.workbench_dir)?;
        assert!(reconcile_paper_ledger(paths).is_err());
        let mut bad = paths.clone();
        bad.workbench_dir = other.join("../other");
        assert!(reconcile_paper_ledger(&bad).is_err());
        Ok(())
    }

    #[test]
    fn money_summary_helpers_reconcile_cash_and_reject_currency_mismatch() -> Result<()> {
        let (ws, req) = fixture()?;
        let _ = buy_paper(&ws.0, &req)?;
        let ledger = reconcile_paper_ledger(&ws.0)?;

        let initial = ledger.initial_cash_money()?;
        let spent = ledger.total_spent_money()?;
        let reconciled = ledger.checked_reconciled_cash_money()?;
        assert_eq!(reconciled, ledger.current_cash_money()?);
        assert_eq!(reconciled.checked_add(&spent)?, initial);

        let eur = Money::new(Decimal::from(100), Currency::parse("EUR")?);
        assert_eq!(
            reconciled.checked_sub(&eur),
            Err(DomainTypeError::CurrencyMismatch {
                lhs: Currency::usd(),
                rhs: Currency::parse("EUR")?,
            })
        );
        Ok(())
    }
}
