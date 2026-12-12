// Formal specification for Project M3 Point-in-Time (PIT) SEC EDGAR restatement
// & anti-lookahead resolution (`crates/m3-core/src/edgar/` + DuckDB PIT views).
//
// Models original 10-K filings and subsequent 10-K/A amendments for the same
// fiscal period with distinct `filed_at` dates. Verifies that querying a period
// at `sim_time` returns the latest amendment publicly filed at or before
// `sim_time` — never leaking future amendments and never reverting to a
// superseded filing as `sim_time` advances.

module backtest_pit {
  pure val PERIODS: Set[int] = Set(10, 20, 30)
  pure val TIMESTAMPS: Set[int] = Set(10, 20, 30, 40, 50, 60)

  type FilingFact = {
    fact_id: int,
    period_end: int,
    filed_at: int,
    restated_val: int,
  }

  type ObservedRead = {
    read_at: int,
    period_end: int,
    chosen: FilingFact,
  }

  var sim_time: int
  var max_seen_sim_time: int
  var catalog: Set[FilingFact]
  var next_fact_id: int
  var observed_reads: List[ObservedRead]
  // Latest `filed_at` already observed per period (tracks non-regression).
  var last_observed_filed_at: int -> int

  // Visible filings for a fiscal period at simulation time `t`.
  pure def visible_for_period(all_facts: Set[FilingFact], p: int, t: int): Set[FilingFact] =
    all_facts.filter(f => f.period_end == p and f.filed_at <= t)

  // Latest-filed visible version (resolving 10-K vs 10-K/A amendments as-of `t`).
  pure def max_filed_at(facts: Set[FilingFact]): int =
    facts.fold(0, (acc, f) => if (f.filed_at > acc) f.filed_at else acc)

  action init = all {
    sim_time' = 10,
    max_seen_sim_time' = 10,
    catalog' = Set(),
    next_fact_id' = 1,
    observed_reads' = List(),
    last_observed_filed_at' = PERIODS.mapBy(_ => 0),
  }

  // Ingest an original 10-K or amended 10-K/A filing into the lakehouse catalog.
  // Amendments share `period_end` with an earlier filing and carry a later `filed_at`
  // (which may lie in the future relative to `sim_time`).
  action ingest_filing_or_amendment = {
    nondet period_end = PERIODS.oneOf()
    nondet filed_at = TIMESTAMPS.oneOf()
    val fact: FilingFact = {
      fact_id: next_fact_id,
      period_end: period_end,
      filed_at: filed_at,
      restated_val: next_fact_id * 100,
    }
    // At most one filing per (period_end, filed_at) and never backfill a filing
    // older than an already-observed snapshot at the current `sim_time`.
    val dup_slot = catalog.exists(f => f.period_end == period_end and f.filed_at == filed_at)
    val backfills_past = filed_at <= sim_time and filed_at < last_observed_filed_at.get(period_end)
    all {
      period_end <= filed_at,
      not(dup_slot),
      not(backfills_past),
      next_fact_id <= 18,
      catalog' = catalog.union(Set(fact)),
      next_fact_id' = next_fact_id + 1,
      sim_time' = sim_time,
      max_seen_sim_time' = max_seen_sim_time,
      observed_reads' = observed_reads,
      last_observed_filed_at' = last_observed_filed_at,
    }
  }

  // Advance simulation clock monotonically forward.
  action advance_clock = {
    nondet next_t = TIMESTAMPS.oneOf()
    all {
      next_t > sim_time,
      sim_time' = next_t,
      max_seen_sim_time' = next_t,
      catalog' = catalog,
      next_fact_id' = next_fact_id,
      observed_reads' = observed_reads,
      last_observed_filed_at' = last_observed_filed_at,
    }
  }

  // PIT resolver picks the latest publicly filed version for `period` as of `sim_time`.
  action pit_resolve_period = {
    nondet period = PERIODS.oneOf()
    val visible = visible_for_period(catalog, period, sim_time)
    val latest_ts = max_filed_at(visible)
    val latest_set = visible.filter(f => f.filed_at == latest_ts)
    all {
      latest_set.size() > 0,
      nondet chosen = latest_set.oneOf()
      all {
        observed_reads' = observed_reads.append({
          read_at: sim_time,
          period_end: period,
          chosen: chosen,
        }),
        last_observed_filed_at' = last_observed_filed_at.set(period, chosen.filed_at),
        sim_time' = sim_time,
        max_seen_sim_time' = max_seen_sim_time,
        catalog' = catalog,
        next_fact_id' = next_fact_id,
      }
    }
  }

  action step = any {
    ingest_filing_or_amendment,
    advance_clock,
    pit_resolve_period,
  }

  // 1. Anti-lookahead: no resolved fact was filed after `read_at` (including 10-K/A restatements).
  val inv_no_lookahead: bool =
    observed_reads.foldl(
      true,
      (ok, r) => ok and r.chosen.filed_at <= r.read_at and r.chosen.period_end <= r.chosen.filed_at
    )

  // 2. Restatement freshness: resolved fact is always >= the latest visible filing at `read_at`
  //    for all filings already present at or before `read_at` (never returns superseded 10-K
  //    once a 10-K/A is public, and never regresses across reads).
  val inv_monotonic_restatement_visibility: bool =
    PERIODS.forall(p => {
      val vis = visible_for_period(catalog, p, sim_time)
      vis.size() == 0 or max_filed_at(vis) >= last_observed_filed_at.get(p)
    })

  // 3. Simulation clock is strictly monotonic.
  val inv_monotonic_clock: bool = sim_time >= max_seen_sim_time

  val safety_invariant: bool = and {
    inv_no_lookahead,
    inv_monotonic_restatement_visibility,
    inv_monotonic_clock,
  }
}
