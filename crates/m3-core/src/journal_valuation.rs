#![deny(clippy::float_arithmetic)]

//! Value the saved cash and positions at a supplied instant. Journal entries are
//! intent only. Keep full Decimal precision until the caller formats the result.

use crate::domain_types::{Currency, DomainTypeError, Money};
use crate::market::validate_quote_session;
use crate::model::{DecisionJournal, PriceSnapshot};
use rust_decimal::Decimal;

#[derive(Debug, PartialEq)]
pub enum HoldingValuation {
    Missing,
    Stale,
    Priced {
        mark: Decimal,
        market_value: Decimal,
        unrealized_pnl: Decimal,
        unrealized_pct: Option<Decimal>,
    },
}

#[derive(Debug, PartialEq)]
pub enum PortfolioValuationStatus {
    Complete {
        holdings_value: Decimal,
        net_worth: Decimal,
        total_return_pct: Option<Decimal>,
        cash_pct: Option<Decimal>,
    },
    Incomplete {
        missing_quote_tickers: Vec<String>,
        stale_quote_tickers: Vec<String>,
        known_cash: Decimal,
        known_priced_holdings_value: Decimal,
    },
}

#[derive(Debug, PartialEq)]
pub struct PortfolioValuation {
    pub status: PortfolioValuationStatus,
    /// One result per position, in journal order.
    pub holdings: Vec<HoldingValuation>,
}

fn percentage(amount: Decimal, base: Decimal) -> Option<Decimal> {
    (base > Decimal::ZERO).then(|| amount / base * Decimal::ONE_HUNDRED)
}

/// Sums monetary amounts in a single currency, rejecting currency mismatches or overflow.
pub fn checked_sum_money(currency: &Currency, amounts: &[Money]) -> Result<Money, DomainTypeError> {
    let mut total = Money::new(Decimal::ZERO, currency.clone());
    for item in amounts {
        total = total.checked_add(item)?;
    }
    Ok(total)
}

/// Computes currency-tagged net worth (`cash + holdings`) while rejecting cross-currency mixing.
pub fn checked_net_worth_money(cash: &Money, holdings: &Money) -> Result<Money, DomainTypeError> {
    cash.checked_add(holdings)
}

impl PortfolioValuation {
    /// Returns the currency-tagged holdings value if the portfolio is complete and `currency` is valid.
    pub fn complete_holdings_money(&self, currency: &Currency) -> Option<Money> {
        match &self.status {
            PortfolioValuationStatus::Complete { holdings_value, .. } => {
                Some(Money::new(*holdings_value, currency.clone()))
            }
            PortfolioValuationStatus::Incomplete { .. } => None,
        }
    }

    /// Returns the currency-tagged net worth if the portfolio is complete and `currency` is valid.
    pub fn complete_net_worth_money(&self, currency: &Currency) -> Option<Money> {
        match &self.status {
            PortfolioValuationStatus::Complete { net_worth, .. } => {
                Some(Money::new(*net_worth, currency.clone()))
            }
            PortfolioValuationStatus::Incomplete { .. } => None,
        }
    }
}

/// Use the same 10-day market-session limit as journal evidence capture.
/// A recent fetch cannot refresh an old or undated market observation.
pub fn evaluate_portfolio(
    journal: &DecisionJournal,
    quotes: &[PriceSnapshot],
    as_of_ms: u64,
) -> PortfolioValuation {
    let journal_currency = Currency::parse(&journal.currency).ok();
    let mut missing_quote_tickers = Vec::new();
    let mut stale_quote_tickers = Vec::new();
    let mut holdings_value = Decimal::ZERO;
    let mut holdings_money = journal_currency
        .as_ref()
        .map(|c| Money::new(Decimal::ZERO, c.clone()));
    let mut holdings = Vec::with_capacity(journal.positions.len());
    for pos in &journal.positions {
        let quote = quotes.iter().find(|q| {
            q.symbol.eq_ignore_ascii_case(&pos.ticker)
                && q.currency.eq_ignore_ascii_case(&journal.currency)
                && q.price > Decimal::ZERO
        });
        let Some(quote) = quote else {
            missing_quote_tickers.push(pos.ticker.clone());
            holdings.push(HoldingValuation::Missing);
            continue;
        };
        if validate_quote_session(quote, as_of_ms).is_err() {
            stale_quote_tickers.push(pos.ticker.clone());
            holdings.push(HoldingValuation::Stale);
            continue;
        }
        let market_value = pos.shares * quote.price;
        if let (Some(acc), Some(q_ccy)) = (
            holdings_money.as_ref(),
            Currency::parse(&quote.currency).ok(),
        ) {
            let item = Money::new(market_value, q_ccy);
            if let Ok(next) = acc.checked_add(&item) {
                holdings_value = next.amount();
                holdings_money = Some(next);
            } else {
                holdings_value += market_value;
            }
        } else {
            holdings_value += market_value;
        }
        let cost = pos.shares * pos.avg_cost;
        let unrealized_pnl = market_value - cost;
        holdings.push(HoldingValuation::Priced {
            mark: quote.price,
            market_value,
            unrealized_pnl,
            unrealized_pct: percentage(unrealized_pnl, cost),
        });
    }

    let status = if missing_quote_tickers.is_empty() && stale_quote_tickers.is_empty() {
        let net_worth = match (&journal_currency, &holdings_money) {
            (Some(ccy), Some(hm)) => {
                checked_net_worth_money(&Money::new(journal.cash_balance, ccy.clone()), hm)
                    .map(|m| m.amount())
                    .unwrap_or_else(|_| journal.cash_balance + holdings_value)
            }
            _ => journal.cash_balance + holdings_value,
        };
        PortfolioValuationStatus::Complete {
            holdings_value,
            net_worth,
            total_return_pct: percentage(net_worth - journal.starting_cash, journal.starting_cash),
            cash_pct: percentage(journal.cash_balance, net_worth),
        }
    } else {
        PortfolioValuationStatus::Incomplete {
            missing_quote_tickers,
            stale_quote_tickers,
            known_cash: journal.cash_balance,
            known_priced_holdings_value: holdings_value,
        }
    };
    debug_assert_eq!(
        holdings.len(),
        journal.positions.len(),
        "portfolio valuation must emit one holding entry per journal position"
    );
    PortfolioValuation { status, holdings }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::market::MAX_QUOTE_SESSION_AGE_MS;
    use crate::model::PaperPosition;

    const NOW: u64 = 1_800_000_000_000;

    fn quote(symbol: &str, market_time_ms: Option<u64>) -> PriceSnapshot {
        PriceSnapshot {
            schema_version: 1,
            symbol: symbol.into(),
            price: Decimal::new(1255, 2),
            previous_close: None,
            currency: "USD".into(),
            exchange: "NYSE".into(),
            market_time_ms,
            fetched_at_ms: NOW,
            source_url: String::new(),
        }
    }

    fn journal(tickers: &[&str]) -> DecisionJournal {
        DecisionJournal {
            schema_version: 1,
            account_note: String::new(),
            currency: "USD".into(),
            starting_cash: Decimal::from(100),
            cash_balance: Decimal::from(85),
            benchmark_symbol: "^GSPC".into(),
            benchmark_start_price: None,
            positions: tickers
                .iter()
                .map(|ticker| PaperPosition {
                    ticker: ticker.to_string(),
                    shares: Decimal::new(5, 1),
                    avg_cost: Decimal::TEN,
                    opened_at: String::new(),
                })
                .collect(),
            entries: vec![],
        }
    }

    #[test]
    fn only_fresh_marks_contribute_until_the_last_gap_is_resolved() {
        let journal = journal(&["MISS", "OLD", "OK"]);
        let cutoff = NOW - MAX_QUOTE_SESSION_AGE_MS;
        let mut quotes = vec![quote("old", Some(cutoff - 1)), quote("OK", Some(cutoff))];
        let valuation = evaluate_portfolio(&journal, &quotes, NOW);
        assert_eq!(valuation.holdings[0], HoldingValuation::Missing);
        assert_eq!(valuation.holdings[1], HoldingValuation::Stale);
        assert_eq!(
            valuation.status,
            PortfolioValuationStatus::Incomplete {
                missing_quote_tickers: vec!["MISS".into()],
                stale_quote_tickers: vec!["OLD".into()],
                known_cash: Decimal::from(85),
                known_priced_holdings_value: Decimal::new(6275, 3),
            }
        );
        quotes.push(quote("MISS", Some(NOW)));
        assert!(matches!(
            evaluate_portfolio(&journal, &quotes, NOW).status,
            PortfolioValuationStatus::Incomplete { .. }
        ));
        quotes[0].market_time_ms = Some(NOW);
        let valuation = evaluate_portfolio(&journal, &quotes, NOW);
        let PortfolioValuationStatus::Complete {
            holdings_value,
            net_worth,
            total_return_pct,
            ..
        } = valuation.status
        else {
            panic!("all holdings now have current quotes")
        };
        assert_eq!(holdings_value, Decimal::new(18825, 3));
        assert_eq!(net_worth, Decimal::new(103825, 3));
        assert_eq!(total_return_pct, Some(Decimal::new(3825, 3)));
    }

    #[test]
    fn missing_market_time_is_stale_even_when_just_fetched() {
        let journal = journal(&["UNDATED"]);
        for time in [None, Some(0)] {
            let valuation = evaluate_portfolio(&journal, &[quote("UNDATED", time)], NOW);
            assert_eq!(valuation.holdings, [HoldingValuation::Stale]);
            assert!(
                matches!(valuation.status, PortfolioValuationStatus::Incomplete {
                stale_quote_tickers, known_priced_holdings_value, ..
            } if stale_quote_tickers == ["UNDATED"] && known_priced_holdings_value.is_zero())
            );
        }
    }

    proptest::proptest! {
        #[test]
        fn changing_cost_never_changes_nav_or_fills_a_quote_gap(cost in 0..=1_000_000i64) {
            let quotes = [quote("OK", Some(NOW)), quote("MISS", Some(NOW))];
            for marks in [&quotes[..1], &quotes[..]] {
                let mut journal = journal(&["OK", "MISS"]);
                let before = evaluate_portfolio(&journal, marks, NOW).status;
                for pos in &mut journal.positions {
                    pos.avg_cost = Decimal::new(cost, 2);
                }
                proptest::prop_assert_eq!(before, evaluate_portfolio(&journal, marks, NOW).status);
            }
        }
    }

    #[test]
    fn cash_only_needs_no_quote_and_zero_start_has_no_return() {
        let mut journal = journal(&[]);
        journal.starting_cash = Decimal::ZERO;
        assert_eq!(
            evaluate_portfolio(&journal, &[], NOW).status,
            PortfolioValuationStatus::Complete {
                net_worth: journal.cash_balance,
                holdings_value: Decimal::ZERO,
                total_return_pct: None,
                cash_pct: Some(Decimal::ONE_HUNDRED),
            }
        );
    }

    #[test]
    fn money_helpers_sum_same_currency_and_reject_currency_mismatch() {
        let usd = Currency::usd();
        let hkd = Currency::parse("HKD").expect("valid HKD");
        let a = Money::new(Decimal::new(1250, 2), usd.clone());
        let b = Money::new(Decimal::new(750, 2), usd.clone());
        let foreign = Money::new(Decimal::new(500, 2), hkd.clone());

        let sum = checked_sum_money(&usd, &[a.clone(), b.clone()]).expect("same currency sum");
        assert_eq!(sum, Money::new(Decimal::new(2000, 2), usd.clone()));

        let err = checked_sum_money(&usd, &[a.clone(), foreign.clone()])
            .expect_err("cross-currency sum must fail");
        assert_eq!(
            err,
            DomainTypeError::CurrencyMismatch {
                lhs: usd.clone(),
                rhs: hkd.clone(),
            }
        );

        let nw_err =
            checked_net_worth_money(&a, &foreign).expect_err("cross-currency net worth must fail");
        assert_eq!(
            nw_err,
            DomainTypeError::CurrencyMismatch { lhs: usd, rhs: hkd }
        );
    }
}
