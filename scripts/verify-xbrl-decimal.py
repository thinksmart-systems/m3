#!/usr/bin/env python3
"""Independent pure-Python Decimal differential verifier for M3 XBRL financial math.

Cross-checks the committed MungerReport and SandboxResult snapshots and a live Rust test
against pure Python `decimal.Decimal` reference implementations (zero float arithmetic):
  - Strict Owner Earnings = OCF - CapEx - SBC (exact)
  - FCF = OCF - CapEx (exact)
  - NOPAT, Invested Capital, ROIC, ROIC on Total Capital, Gross Margin
  - Incremental ROIC from two annual periods in one SEC Company Facts filing
  - 5-year consecutive ROIC / Gross Margin mean & population stddev
  - ValuationSnapshot (FY & TTM): OE/share, Market Cap, EV, Strict FCF Yield (MCap & EV),
    Fair Value Low/High, Strike Price, Distance to Strike %, Implied Growth %, Expected Return %
  - Sandbox valuation metrics
"""

from __future__ import annotations

import json
import subprocess
import sys
from datetime import date
from decimal import Decimal, ROUND_HALF_EVEN, getcontext
from pathlib import Path

getcontext().prec = 28

HUNDRED = Decimal("100")
ZERO = Decimal("0")
ONE = Decimal("1")
MAX_TAX_RATE = Decimal("0.35")
DEFAULT_TAX_RATE = Decimal("0.21")
RATIO_TOL = Decimal("1e-12")
DP2_QUANT = Decimal("0.01")
DP4_QUANT = Decimal("0.0001")


def check_rounded(
    name: str,
    expected: Decimal | None,
    actual: Decimal | None,
    quant: Decimal,
    errors: list[str],
) -> None:
    if expected is None and actual is None:
        return
    if expected is None or actual is None:
        errors.append(f"[ROUNDED] {name}: expected {expected}, got {actual}")
        return
    expected_q = expected.quantize(quant, rounding=ROUND_HALF_EVEN)
    if expected_q != actual:
        errors.append(f"[ROUNDED] {name}: expected {expected_q} (from {expected}), got {actual}")


def d(val: str | int | None) -> Decimal | None:
    if val is None:
        return None
    return Decimal(str(val))


def load_insta_json_snapshot(path: Path) -> dict:
    raw = path.read_text(encoding="utf-8")
    lines = raw.splitlines()
    if not lines or lines[0].strip() != "---":
        raise ValueError(f"Expected insta frontmatter in {path}")
    end_idx = None
    for idx in range(1, len(lines)):
        if lines[idx].strip() == "---":
            end_idx = idx
            break
    if end_idx is None:
        raise ValueError(f"Unterminated insta frontmatter in {path}")
    body = "\n".join(lines[end_idx + 1 :])
    return json.loads(body)


def check_exact(name: str, expected: Decimal | None, actual: Decimal | None, errors: list[str]) -> None:
    if expected != actual:
        errors.append(f"[EXACT] {name}: expected {expected}, got {actual}")


def check_close(
    name: str,
    expected: Decimal | None,
    actual: Decimal | None,
    errors: list[str],
    tol: Decimal = RATIO_TOL,
) -> None:
    if expected is None and actual is None:
        return
    if expected is None or actual is None:
        errors.append(f"[CLOSE] {name}: expected {expected}, got {actual}")
        return
    diff = abs(expected - actual)
    scale = max(ONE, abs(expected))
    if diff > tol * scale:
        errors.append(f"[CLOSE] {name}: expected {expected}, got {actual} (diff={diff})")


def compute_row(rec: dict) -> dict[str, Decimal | None]:
    revenue = Decimal(rec["revenue"])
    gross_profit = Decimal(rec["gross_profit"])
    ebit = Decimal(rec["ebit"])
    tax_expense = Decimal(rec["tax_expense"])
    pretax_income = Decimal(rec["pretax_income"])
    ocf = Decimal(rec["ocf"])
    capex = Decimal(rec["capex"])
    sbc = Decimal(rec["sbc"])
    cash_and_st = d(rec.get("cash_and_st"))
    total_debt = Decimal(rec["total_debt"])
    equity = Decimal(rec["equity"])
    diluted_shares = Decimal(rec["diluted_shares"])

    gross_margin_pct = (gross_profit / revenue) * HUNDRED if revenue > ZERO else None
    if pretax_income > ZERO:
        eff_tax = tax_expense / pretax_income
        if eff_tax < ZERO:
            eff_tax = ZERO
        elif eff_tax > MAX_TAX_RATE:
            eff_tax = MAX_TAX_RATE
    else:
        eff_tax = DEFAULT_TAX_RATE

    nopat = ebit * (ONE - eff_tax)
    cash_val = cash_and_st if cash_and_st is not None else ZERO
    invested_capital = total_debt + equity - cash_val
    roic_pct = (nopat / invested_capital) * HUNDRED if invested_capital > ZERO else None
    total_capital = total_debt + equity
    roic_total_capital_pct = (nopat / total_capital) * HUNDRED if total_capital > ZERO else None

    fcf = ocf - capex
    strict_oe = ocf - capex - sbc
    sbc_to_ocf_pct = (sbc / ocf) * HUNDRED if ocf > ZERO else None
    net_debt = total_debt - cash_val

    return {
        "gross_margin_pct": gross_margin_pct,
        "nopat": nopat,
        "invested_capital": invested_capital,
        "roic_pct": roic_pct,
        "roic_total_capital_pct": roic_total_capital_pct,
        "fcf": fcf,
        "strict_owner_earnings": strict_oe,
        "sbc_to_ocf_pct": sbc_to_ocf_pct,
        "net_debt": net_debt,
        "diluted_shares": diluted_shares,
    }


def verify_incremental_roic(root: Path, errors: list[str]) -> int:
    # Rebuild both annual rows independently from one PTC 10-K.
    path = root / "crates/m3-core/tests/fixtures/ptc_10k_2025_excerpt.json"
    tags = json.loads(path.read_text(encoding="utf-8"), parse_float=Decimal)["facts"]["us-gaap"]
    fields = {
        "revenue": "RevenueFromContractWithCustomerExcludingAssessedTax",
        "gross_profit": "GrossProfit",
        "ebit": "OperatingIncomeLoss",
        "tax_expense": "IncomeTaxExpenseBenefit",
        "pretax_income": "IncomeLossFromContinuingOperationsBeforeIncomeTaxesExtraordinaryItemsNoncontrollingInterest",
        "ocf": "NetCashProvidedByUsedInOperatingActivities",
        "capex": "PaymentsToAcquirePropertyPlantAndEquipment",
        "sbc": "ShareBasedCompensation",
        "cash_and_st": "CashAndCashEquivalentsAtCarryingValue",
        "total_debt": "DebtLongtermAndShorttermCombinedAmount",
        "equity": "StockholdersEquity",
        "diluted_shares": "WeightedAverageNumberOfDilutedSharesOutstanding",
    }
    periods = {}
    for field, tag in fields.items():
        unit = "shares" if field == "diluted_shares" else "USD"
        for fact in tags[tag]["units"][unit]:
            row = periods.setdefault(date.fromisoformat(fact["end"]), {})
            if fact["accn"] != "0001193125-25-291326" or field in row:
                raise ValueError(f"Unexpected or duplicate PTC fact: {tag}")
            row[field] = fact["val"]

    prior, latest = sorted(periods)
    before, after = compute_row(periods[prior]), compute_row(periods[latest])
    capital_change = after["invested_capital"] - before["invested_capital"]
    nopat_change = after["nopat"] - before["nopat"]
    if not 300 <= (latest - prior).days <= 430 or capital_change <= ZERO or nopat_change == ZERO:
        raise ValueError("PTC fixture must exercise nonzero incremental ROIC over consecutive years")
    expected = (nopat_change / capital_change) * HUNDRED

    # Run the production formula via its unit test so a stale golden cannot mask a regression.
    test = "method_study::tests::incremental_roic_from_ptc_xbrl"
    result = subprocess.run(
        ["cargo", "test", "--locked", "-q", "-p", "m3-core", "--lib", "--", "--exact", test, "--nocapture"],
        cwd=root, stdout=subprocess.PIPE, text=True,
    )
    values = [word.split("=", 1)[1] for word in result.stdout.split() if word.startswith("incremental_roic=")]
    if result.returncode or len(values) != 1:
        raise RuntimeError(f"Expected one successful {test} result, got: {result.stdout}")
    check_close("PTC.incremental_roic", expected, Decimal(values[0]), errors)
    return 1


def compute_valuation(
    row: dict[str, Decimal | None],
    price: Decimal,
    assumptions: dict,
) -> dict[str, Decimal | None]:
    shares = row["diluted_shares"]
    strict_oe = row["strict_owner_earnings"]
    net_debt = row["net_debt"]
    multiple_low = Decimal(assumptions["multiple_low"])
    multiple_high = Decimal(assumptions["multiple_high"])
    target_return = Decimal(assumptions["target_return_pct"])
    expected_growth = Decimal(assumptions["expected_growth_pct"])
    strike_override = d(assumptions.get("strike_price_override"))

    assert shares is not None and strict_oe is not None and net_debt is not None
    oe_per_share = strict_oe / shares if shares > ZERO else None
    fair_value_low = oe_per_share * multiple_low if oe_per_share is not None and oe_per_share > ZERO else None
    fair_value_high = oe_per_share * multiple_high if oe_per_share is not None and oe_per_share > ZERO else None
    strike_price = strike_override if strike_override is not None else fair_value_low

    market_cap = price * shares if shares > ZERO else None
    enterprise_value = market_cap + net_debt if market_cap is not None else None
    yield_mcap = (strict_oe / market_cap) * HUNDRED if market_cap is not None and market_cap > ZERO else None
    yield_ev = (strict_oe / enterprise_value) * HUNDRED if enterprise_value is not None and enterprise_value > ZERO else None
    distance = ((price - strike_price) / strike_price) * HUNDRED if strike_price is not None and strike_price > ZERO else None
    implied_growth = target_return - yield_mcap if yield_mcap is not None else None
    expected_total_return = yield_mcap + expected_growth if yield_mcap is not None else None

    return {
        "strict_owner_earnings": strict_oe,
        "owner_earnings_per_share": oe_per_share,
        "market_cap": market_cap,
        "enterprise_value": enterprise_value,
        "strict_fcf_yield_mcap_pct": yield_mcap,
        "strict_fcf_yield_ev_pct": yield_ev,
        "fair_value_low": fair_value_low,
        "fair_value_high": fair_value_high,
        "strike_price": strike_price,
        "distance_to_strike_pct": distance,
        "implied_growth_for_target_pct": implied_growth,
        "expected_total_return_pct": expected_total_return,
    }


def mean_and_stddev(values: list[Decimal]) -> tuple[Decimal, Decimal]:
    n = Decimal(len(values))
    mean = sum(values, ZERO) / n
    var = sum(((v - mean) * (v - mean) for v in values), ZERO) / n
    return mean, var.sqrt()


def verify_row(prefix: str, expected: dict[str, Decimal | None], actual: dict, errors: list[str]) -> int:
    checked = 0
    for key in ("fcf", "strict_owner_earnings", "invested_capital", "net_debt"):
        check_exact(f"{prefix}.{key}", expected[key], d(actual.get(key)), errors)
        checked += 1
    check_rounded(f"{prefix}.nopat", expected["nopat"], d(actual.get("nopat")), DP2_QUANT, errors)
    checked += 1
    for key in ("gross_margin_pct", "roic_pct", "roic_total_capital_pct", "sbc_to_ocf_pct"):
        check_rounded(f"{prefix}.{key}", expected[key], d(actual.get(key)), DP4_QUANT, errors)
        checked += 1
    return checked


def verify_valuation(prefix: str, expected: dict[str, Decimal | None], actual: dict, errors: list[str]) -> int:
    checked = 0
    for key in ("strict_owner_earnings", "market_cap", "enterprise_value"):
        check_exact(f"{prefix}.{key}", expected[key], d(actual.get(key)), errors)
        checked += 1
    for key in ("owner_earnings_per_share", "fair_value_low", "fair_value_high", "strike_price"):
        check_rounded(f"{prefix}.{key}", expected[key], d(actual.get(key)), DP2_QUANT, errors)
        checked += 1
    for key in (
        "strict_fcf_yield_mcap_pct",
        "strict_fcf_yield_ev_pct",
        "distance_to_strike_pct",
        "implied_growth_for_target_pct",
        "expected_total_return_pct",
    ):
        check_rounded(f"{prefix}.{key}", expected[key], d(actual.get(key)), DP4_QUANT, errors)
        checked += 1
    return checked


def main() -> int:
    root = Path(__file__).resolve().parent.parent
    fixture_path = root / "crates/m3-core/tests/fixtures/xbrl_sample_case.json"
    report_snap_path = (
        root / "crates/m3-core/tests/snapshots/golden_munger_report__munger_report_xbrl_sample.snap"
    )
    sandbox_snap_path = (
        root / "crates/m3-core/tests/snapshots/golden_munger_report__sandbox_valuation_golden.snap"
    )

    fixture = json.loads(fixture_path.read_text(encoding="utf-8"))
    report = load_insta_json_snapshot(report_snap_path)
    sandbox = load_insta_json_snapshot(sandbox_snap_path)

    errors: list[str] = []
    checks = 0

    annual_inputs = fixture["facts"]["annuals"]
    annual_outputs = report["annual_rows"]
    if len(annual_inputs) != len(annual_outputs):
        errors.append(f"annual_rows count mismatch: {len(annual_inputs)} vs {len(annual_outputs)}")
        print("\n".join(errors), file=sys.stderr)
        return 1

    computed_annuals: list[dict[str, Decimal | None]] = []
    for inp, out in zip(annual_inputs, annual_outputs):
        comp = compute_row(inp)
        computed_annuals.append(comp)
        checks += verify_row(f"FY{inp['fiscal_year']}", comp, out, errors)

    checks += verify_incremental_roic(root, errors)

    # 5-year averages and stddevs
    roic_vals = [c["roic_pct"] for c in computed_annuals[-5:] if c["roic_pct"] is not None]
    gm_vals = [c["gross_margin_pct"] for c in computed_annuals[-5:] if c["gross_margin_pct"] is not None]
    roic_mean, roic_std = mean_and_stddev(roic_vals)
    gm_mean, gm_std = mean_and_stddev(gm_vals)
    check_rounded("roic_5y_avg_pct", roic_mean, d(report.get("roic_5y_avg_pct")), DP4_QUANT, errors)
    check_rounded("roic_5y_stddev_pct", roic_std, d(report.get("roic_5y_stddev_pct")), DP4_QUANT, errors)
    check_rounded("gross_margin_5y_avg_pct", gm_mean, d(report.get("gross_margin_5y_avg_pct")), DP4_QUANT, errors)
    check_rounded("gross_margin_5y_stddev_pct", gm_std, d(report.get("gross_margin_5y_stddev_pct")), DP4_QUANT, errors)
    checks += 4

    price = Decimal(fixture["price"]["price"])
    assumptions = fixture["company"]["assumptions"]

    # Latest FY valuation
    fy_val = compute_valuation(computed_annuals[-1], price, assumptions)
    checks += verify_valuation("fy_valuation", fy_val, report["fy_valuation"], errors)

    # TTM row and valuation
    ttm_comp = compute_row(fixture["facts"]["ttm"])
    checks += verify_row("TTM", ttm_comp, report["ttm_row"], errors)
    ttm_val = compute_valuation(ttm_comp, price, assumptions)
    checks += verify_valuation("ttm_valuation", ttm_val, report["ttm_valuation"], errors)

    # Sandbox golden verification
    sb_oe = Decimal("17.41")
    sb_price = Decimal("780")
    sb_mult = Decimal("24")
    sb_target = Decimal("10")
    sb_growth = Decimal("8")
    sb_fv = sb_oe * sb_mult
    sb_dist = ((sb_price - sb_fv) / sb_fv) * HUNDRED
    sb_yield = (sb_oe / sb_price) * HUNDRED
    sb_imp = sb_target - sb_yield
    sb_ret = sb_yield + sb_growth

    check_rounded("sandbox.fair_value", sb_fv, d(sandbox.get("fair_value")), DP2_QUANT, errors)
    check_rounded("sandbox.distance_to_strike_pct", sb_dist, d(sandbox.get("distance_to_strike_pct")), DP4_QUANT, errors)
    check_rounded("sandbox.strict_fcf_yield_pct", sb_yield, d(sandbox.get("strict_fcf_yield_pct")), DP4_QUANT, errors)
    check_rounded("sandbox.implied_growth_for_target_pct", sb_imp, d(sandbox.get("implied_growth_for_target_pct")), DP4_QUANT, errors)
    check_rounded("sandbox.expected_total_return_pct", sb_ret, d(sandbox.get("expected_total_return_pct")), DP4_QUANT, errors)
    checks += 5

    if errors:
        print(f"XBRL Decimal differential verification FAILED ({len(errors)} mismatches):", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    print(f"XBRL Decimal differential verification passed ({checks} pure-Decimal metric checks, 0 mismatches).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
