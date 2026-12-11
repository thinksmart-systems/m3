// Formal specification for Project M3 v0.8 deterministic RiskEngine invariants.
//
// Models the non-bypassable Rust validation gate between any Alan / strategy
// order intent and a BrokerAdapter (see ROADMAP.md v0.8). All monetary quantities
// are represented in integer cents/units (matching fixed-point Decimal arithmetic).
module risk_engine {
  // ---- Risk policy constants (owner-defined Mandate bounds) ----
  pure val MAX_SLEEVE_CAPITAL: int = 100000
  pure val MAX_POSITION_PCT: int = 25          // Max 25% of sleeve capital in one symbol
  pure val COLLAR_BPS: int = 500               // +/- 5.00% limit-price collar around ref price
  pure val MAX_DRAWDOWN_BPS: int = 1500        // 15.00% peak-to-trough drawdown circuit breaker
  pure val BPS_DENOM: int = 10000

  pure val SYMBOLS: Set[str] = Set("BRK.B", "COST", "MCO")

  type OrderRecord = {
    symbol: str,
    notional: int,
    limit_price: int,
    ref_price: int,
    kill_switch_at_accept: bool,
    breaker_at_accept: bool,
  }

  // ---- State variables ----
  var cash: int
  var positions: str -> int
  var peak_equity: int
  var current_equity: int
  var circuit_breaker_tripped: bool
  var kill_switch_active: bool
  var accepted_orders: List[OrderRecord]

  // ---- Pure helper operators ----
  pure def pos_of(ps: str -> int, sym: str): int =
    if (ps.keys().contains(sym)) ps.get(sym) else 0

  pure def total_exposure(ps: str -> int): int =
    SYMBOLS.fold(0, (acc, s) => acc + pos_of(ps, s))

  pure def within_price_collar(limit_p: int, ref_p: int): bool =
    and {
      ref_p > 0,
      limit_p > 0,
      limit_p * BPS_DENOM >= ref_p * (BPS_DENOM - COLLAR_BPS),
      limit_p * BPS_DENOM <= ref_p * (BPS_DENOM + COLLAR_BPS),
    }

  pure def drawdown_exceeded(peak: int, equity: int): bool =
    and {
      peak > 0,
      (peak - equity) * BPS_DENOM > peak * MAX_DRAWDOWN_BPS,
    }

  // ---- Initial state ----
  action init = all {
    cash' = MAX_SLEEVE_CAPITAL,
    positions' = SYMBOLS.mapBy(_ => 0),
    peak_equity' = MAX_SLEEVE_CAPITAL,
    current_equity' = MAX_SLEEVE_CAPITAL,
    circuit_breaker_tripped' = false,
    kill_switch_active' = false,
    accepted_orders' = List(),
  }

  // ---- Transitions ----

  // Submit and validate a new buy limit order through the deterministic RiskEngine gate.
  action submit_buy_order = {
    nondet sym = oneOf(SYMBOLS)
    nondet notional = oneOf(Set(5000, 10000, 20000, 30000))
    nondet ref_price = oneOf(Set(100, 200, 500))
    nondet limit_price = oneOf(Set(90, 96, 100, 104, 110, 195, 200, 208, 480, 500, 520))

    val new_pos = pos_of(positions, sym) + notional
    val new_exposure = total_exposure(positions) + notional
    val new_cash = cash - notional

    all {
      // 1. Kill Switch always blocks new orders
      not(kill_switch_active),
      // 2. Drawdown circuit breaker blocks new exposure-increasing orders
      not(circuit_breaker_tripped),
      not(drawdown_exceeded(peak_equity, current_equity)),
      // 3. Capital ceiling (sleeve capital cap)
      new_exposure <= MAX_SLEEVE_CAPITAL,
      // 4. Single-position cap
      new_pos * 100 <= MAX_POSITION_PCT * MAX_SLEEVE_CAPITAL,
      // 5. Zero naked leverage (cash-secured only; no margin borrowing)
      new_cash >= 0,
      // 6. Limit-only price collar bounds
      within_price_collar(limit_price, ref_price),

      // Commit state update + immutable audit entry
      cash' = new_cash,
      positions' = positions.set(sym, new_pos),
      peak_equity' = peak_equity,
      current_equity' = current_equity,
      circuit_breaker_tripped' = circuit_breaker_tripped,
      kill_switch_active' = kill_switch_active,
      accepted_orders' = accepted_orders.append({
        symbol: sym,
        notional: notional,
        limit_price: limit_price,
        ref_price: ref_price,
        kill_switch_at_accept: kill_switch_active,
        breaker_at_accept: circuit_breaker_tripped,
      }),
    }
  }

  // Mark-to-market equity update that updates peak equity and trips the drawdown circuit breaker.
  action mark_to_market = {
    nondet delta = oneOf(Set(-10000, -5000, 0, 5000, 10000))
    val next_eq = if (current_equity + delta < 0) 0 else current_equity + delta
    val next_peak = if (next_eq > peak_equity) next_eq else peak_equity
    val tripped = circuit_breaker_tripped or drawdown_exceeded(next_peak, next_eq)

    all {
      cash' = cash,
      positions' = positions,
      peak_equity' = next_peak,
      current_equity' = next_eq,
      circuit_breaker_tripped' = tripped,
      kill_switch_active' = kill_switch_active,
      accepted_orders' = accepted_orders,
    }
  }

  // Owner invokes instant Kill Switch (`m3 broker halt`).
  action engage_kill_switch = all {
    cash' = cash,
    positions' = positions,
    peak_equity' = peak_equity,
    current_equity' = current_equity,
    circuit_breaker_tripped' = circuit_breaker_tripped,
    kill_switch_active' = true,
    accepted_orders' = accepted_orders,
  }

  // Owner explicitly resets Kill Switch after manual review (never automatic).
  action release_kill_switch = all {
    kill_switch_active,
    cash' = cash,
    positions' = positions,
    peak_equity' = peak_equity,
    current_equity' = current_equity,
    circuit_breaker_tripped' = circuit_breaker_tripped,
    kill_switch_active' = false,
    accepted_orders' = accepted_orders,
  }

  action step = any {
    submit_buy_order,
    mark_to_market,
    engage_kill_switch,
    release_kill_switch,
  }

  // ---- Safety Invariants ----

  // Invariant 1: Total deployed exposure never exceeds the sleeve capital ceiling.
  val inv_capital_ceiling: bool =
    total_exposure(positions) <= MAX_SLEEVE_CAPITAL

  // Invariant 2: Every single position stays within the single-position weight cap.
  val inv_single_position_cap: bool =
    SYMBOLS.forall(s => pos_of(positions, s) * 100 <= MAX_POSITION_PCT * MAX_SLEEVE_CAPITAL)

  // Invariant 3: Zero naked leverage (cash never negative, no short positions).
  val inv_zero_naked_leverage: bool = and {
    cash >= 0,
    SYMBOLS.forall(s => pos_of(positions, s) >= 0),
    cash + total_exposure(positions) == MAX_SLEEVE_CAPITAL,
  }

  // Invariant 4: Every accepted order satisfied the limit-price collar bounds.
  val inv_price_collar: bool =
    accepted_orders.foldl(true, (ok, o) => ok and within_price_collar(o.limit_price, o.ref_price))

  // Invariant 5: Drawdown circuit breaker is tripped whenever drawdown exceeds threshold,
  // and no order was accepted while the breaker was tripped.
  val inv_drawdown_breaker: bool = and {
    drawdown_exceeded(peak_equity, current_equity) implies circuit_breaker_tripped,
    accepted_orders.foldl(true, (ok, o) => ok and not(o.breaker_at_accept)),
  }

  // Invariant 6: Kill Switch always blocks new orders.
  val inv_kill_switch_blocks_orders: bool =
    accepted_orders.foldl(true, (ok, o) => ok and not(o.kill_switch_at_accept))

  val safety_invariant: bool = and {
    inv_capital_ceiling,
    inv_single_position_cap,
    inv_zero_naked_leverage,
    inv_price_collar,
    inv_drawdown_breaker,
    inv_kill_switch_blocks_orders,
  }
}
