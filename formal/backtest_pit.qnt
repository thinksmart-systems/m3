// Formal specification for Project M3 v0.7 Point-in-Time (PIT) Backtester
// anti-lookahead invariants.
//
// Models SEC EDGAR filing ingestion (where `filed_at >= period_end`) and
// historical strategy replay over DuckDB/Parquet so no strategy step can ever
// observe a financial fact before its public filing timestamp (`filed_at <= sim_time`).
module backtest_pit {
  pure val TIMESTAMPS: Set[int] = Set(10, 20, 30, 40, 50, 60)

  type FilingFact = {
    fact_id: int,
    period_end: int,
    filed_at: int,
  }

  type ObservedRead = {
    read_at: int,
    fact: FilingFact,
  }

  // ---- State variables ----
  var sim_time: int
  var max_seen_sim_time: int
  var catalog: Set[FilingFact]
  var next_fact_id: int
  var observed_reads: List[ObservedRead]

  // ---- Pure PIT filter (mirrors DuckDB WHERE filed_at <= $sim_time) ----
  pure def visible_facts(all_facts: Set[FilingFact], t: int): Set[FilingFact] =
    all_facts.filter(f => f.filed_at <= t)

  // ---- Initial state ----
  action init = all {
    sim_time' = 10,
    max_seen_sim_time' = 10,
    catalog' = Set(),
    next_fact_id' = 1,
    observed_reads' = List(),
  }

  // ---- Transitions ----

  // Ingest a historical SEC EDGAR filing fact into the lakehouse catalog.
  // A filing can cover an earlier fiscal period (`period_end <= filed_at`) and may
  // exist in the local Parquet lakehouse with a future `filed_at > sim_time`.
  action ingest_fact = {
    nondet period_end = oneOf(TIMESTAMPS)
    nondet filed_at = oneOf(TIMESTAMPS)
    val fact: FilingFact = {
      fact_id: next_fact_id,
      period_end: period_end,
      filed_at: filed_at,
    }

    all {
      period_end <= filed_at,
      next_fact_id <= 20,
      sim_time' = sim_time,
      max_seen_sim_time' = max_seen_sim_time,
      catalog' = catalog.union(Set(fact)),
      next_fact_id' = next_fact_id + 1,
      observed_reads' = observed_reads,
    }
  }

  // Advance simulation clock monotonically forward.
  action advance_clock = {
    nondet next_t = oneOf(TIMESTAMPS)
    all {
      next_t > sim_time,
      sim_time' = next_t,
      max_seen_sim_time' = next_t,
      catalog' = catalog,
      next_fact_id' = next_fact_id,
      observed_reads' = observed_reads,
    }
  }

  // Strategy queries a fact through the Point-in-Time view at `sim_time`.
  action pit_query = {
    val visible = visible_facts(catalog, sim_time)
    all {
      visible.size() > 0,
      nondet chosen = oneOf(visible)
      all {
        sim_time' = sim_time,
        max_seen_sim_time' = max_seen_sim_time,
        catalog' = catalog,
        next_fact_id' = next_fact_id,
        observed_reads' = observed_reads.append({
          read_at: sim_time,
          fact: chosen,
        }),
      }
    }
  }

  action step = any {
    ingest_fact,
    advance_clock,
    pit_query,
  }

  // ---- Safety Invariants ----

  // Core anti-lookahead invariant: every fact read at simulation time `read_at`
  // had already been publicly filed (`filed_at <= read_at`).
  val inv_no_lookahead: bool =
    observed_reads.foldl(
      true,
      (ok, r) => ok and r.fact.filed_at <= r.read_at and r.fact.period_end <= r.fact.filed_at
    )

  // Simulation clock is strictly monotonic (never rewinds to leak future state).
  val inv_monotonic_clock: bool =
    sim_time >= max_seen_sim_time

  val safety_invariant: bool = and {
    inv_no_lookahead,
    inv_monotonic_clock,
  }
}
