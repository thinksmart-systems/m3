// Models edgar/extract.rs pick_flow_for_period for one prioritized SEC tag.
// The inputs are already filtered to 10-K / 10-K/A and a unit. This is not a
// point-in-time backtest: production has no as-of cutoff in this selector.
module annual_filing_selection {
  type Fact = { endOffset: int, duration: int, filed: int }

  var facts: Set[Fact]
  var selection: Set[Fact]
  var evaluated: bool

  pure def eligible(f: Fact): bool =
    f.endOffset >= -15 and f.endOffset <= 15 and f.duration >= 330 and f.duration <= 395

  pure def distance(f: Fact): int = if (f.endOffset < 0) -f.endOffset else f.endOffset

  action load(input: Set[Fact]): bool = all {
    facts' = input,
    selection' = Set(),
    evaluated' = false,
  }

  action init = load(Set())

  action chooseFiling = {
    val usable = facts.filter(eligible)
    val nearest = usable.fold(16, (best, f) => if (distance(f) < best) distance(f) else best)
    val nearby = usable.filter(f => distance(f) == nearest)
    val latest = nearby.fold(0, (best, f) => if (f.filed > best) f.filed else best)
    val winners = nearby.filter(f => f.filed == latest)
    all {
      facts' = facts,
      evaluated' = true,
      if (winners.size() == 0) selection' = Set()
      else {
        nondet chosen = winners.oneOf()
        selection' = Set(chosen)
      },
    }
  }

  action step = any {
    nondet endOffset = Set(-16, -15, -2, 0, 2, 15, 16).oneOf()
    nondet duration = Set(329, 330, 365, 395, 396).oneOf()
    nondet filed = Set(10, 20, 30).oneOf()
    load(facts.union(Set({ endOffset: endOffset, duration: duration, filed: filed }))),
    chooseFiling,
  }

  val safety_invariant = not(evaluated) or all {
    selection.size() == (if (facts.exists(eligible)) 1 else 0),
    selection.subseteq(facts),
    selection.forall(chosen => all {
      eligible(chosen),
      facts.forall(other => eligible(other) implies (
        distance(chosen) < distance(other) or
        (distance(chosen) == distance(other) and chosen.filed >= other.filed)
      )),
    }),
  }

  pure val ORIGINAL = { endOffset: 0, duration: 365, filed: 10 }
  pure val AMENDMENT = { endOffset: 0, duration: 365, filed: 20 }
  pure val NEARBY_NEWER = { endOffset: -2, duration: 365, filed: 30 }
  pure val SHORTER = { endOffset: 0, duration: 329, filed: 40 }
  pure val OUTSIDE_WINDOW = { endOffset: 16, duration: 365, filed: 50 }

  run selectsExactEndBeforeTheLatestRestatementTest = init
    .then(load(Set(ORIGINAL, NEARBY_NEWER)))
    .then(chooseFiling)
    .expect(safety_invariant and selection == Set(ORIGINAL))
    .then(load(Set(ORIGINAL, AMENDMENT, NEARBY_NEWER, SHORTER, OUTSIDE_WINDOW)))
    .then(chooseFiling)
    .expect(safety_invariant and selection == Set(AMENDMENT))

  run noEligibleFilingYieldsNoSelectionTest = init
    .then(load(Set(SHORTER, OUTSIDE_WINDOW)))
    .then(chooseFiling)
    .expect(safety_invariant and selection == Set())
}
