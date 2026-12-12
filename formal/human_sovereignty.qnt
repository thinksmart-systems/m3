// Formal state-machine specification of M3's implemented v0.6.5 invariants:
//   1. Human Sovereignty (`crates/m3-core/src/domain_types.rs`, `store.rs`):
//      AI draft updates may never create, mutate, or erase `human_judgment`.
//   2. Append-Only Decision Journal (`crates/m3-core/src/atomic_io.rs`):
//      committed journal entries are immutable and monotonically growing.
//   3. Hard Monthly Budget Ceiling (`crates/m3-core/src/budget.rs`):
//      AI LLM spend never exceeds the configured hard monthly cap.
//
// Run with:
//   just formal-check
//   quint typecheck formal/human_sovereignty.qnt
//   quint run --max-steps=50 --max-samples=500 --invariant=safety_invariant formal/human_sovereignty.qnt

module human_sovereignty {
  pure val HARD_CAP_CENTS: int = 5000
  pure val STANCES: Set[str] = Set("Core", "Watch", "TooHard", "Out")
  pure val COST_STEPS: Set[int] = Set(50, 200, 1000, 2500)

  type HumanJudgment = {
    signed: bool,
    stance: str,
    version: int,
  }

  var aiDraftRev: int
  var humanJudgment: HumanJudgment
  var lastHumanSnapshot: HumanJudgment
  var journal: List[int]
  var prevJournalPrefix: List[int]
  var monthlySpendCents: int
  var aiViolatedSovereignty: bool

  action init = all {
    aiDraftRev' = 0,
    humanJudgment' = { signed: false, stance: "None", version: 0 },
    lastHumanSnapshot' = { signed: false, stance: "None", version: 0 },
    journal' = List(),
    prevJournalPrefix' = List(),
    monthlySpendCents' = 0,
    aiViolatedSovereignty' = false,
  }

  // AI updates dossier draft (through `DossierDraft` API, never touching human_judgment)
  // while guarded by the hard monthly budget gate.
  action aiUpdateDraft = {
    nondet cost = COST_STEPS.oneOf()
    all {
      monthlySpendCents + cost <= HARD_CAP_CENTS,
      aiDraftRev' = aiDraftRev + 1,
      monthlySpendCents' = monthlySpendCents + cost,
      // DossierDraft storage API structurally preserves human_judgment verbatim.
      humanJudgment' = humanJudgment,
      lastHumanSnapshot' = lastHumanSnapshot,
      aiViolatedSovereignty' = (aiViolatedSovereignty or (humanJudgment != lastHumanSnapshot)),
      journal' = journal,
      prevJournalPrefix' = prevJournalPrefix,
    }
  }

  // Human explicitly signs off or revises `human_judgment` (e.g., after Feynman check).
  action humanSignOff = {
    nondet stance = STANCES.oneOf()
    val nextJudgment: HumanJudgment = {
      signed: true,
      stance: stance,
      version: humanJudgment.version + 1,
    }
    all {
      humanJudgment' = nextJudgment,
      lastHumanSnapshot' = nextJudgment,
      aiDraftRev' = aiDraftRev,
      monthlySpendCents' = monthlySpendCents,
      aiViolatedSovereignty' = aiViolatedSovereignty,
      journal' = journal,
      prevJournalPrefix' = prevJournalPrefix,
    }
  }

  // Append an immutable decision entry to `workbench/journal.json`.
  action appendJournalEntry = {
    val nextEntryId = journal.length() + 1
    all {
      journal.length() < 30,
      prevJournalPrefix' = journal,
      journal' = journal.append(nextEntryId),
      aiDraftRev' = aiDraftRev,
      humanJudgment' = humanJudgment,
      lastHumanSnapshot' = lastHumanSnapshot,
      monthlySpendCents' = monthlySpendCents,
      aiViolatedSovereignty' = aiViolatedSovereignty,
    }
  }

  // Monthly budget rollover resets spend counter without disturbing human judgment or journal.
  action rolloverMonth = all {
    monthlySpendCents > 0,
    monthlySpendCents' = 0,
    aiDraftRev' = aiDraftRev,
    humanJudgment' = humanJudgment,
    lastHumanSnapshot' = lastHumanSnapshot,
    aiViolatedSovereignty' = aiViolatedSovereignty,
    journal' = journal,
    prevJournalPrefix' = prevJournalPrefix,
  }

  action step = any {
    aiUpdateDraft,
    humanSignOff,
    appendJournalEntry,
    rolloverMonth,
  }

  // 1. Human sovereignty: human_judgment always equals the last explicit human sign-off.
  val inv_human_sovereignty: bool = and {
    not(aiViolatedSovereignty),
    humanJudgment == lastHumanSnapshot,
  }

  // 2. Append-only journal: length never shrinks and prior prefix is preserved verbatim.
  val inv_append_only_journal: bool = and {
    journal.length() >= prevJournalPrefix.length(),
    journal.slice(0, prevJournalPrefix.length()) == prevJournalPrefix,
  }

  // 3. Hard monthly budget ceiling is never exceeded or negative.
  val inv_budget_hard_cap: bool = and {
    monthlySpendCents >= 0,
    monthlySpendCents <= HARD_CAP_CENTS,
  }

  val safety_invariant: bool = and {
    inv_human_sovereignty,
    inv_append_only_journal,
    inv_budget_hard_cap,
  }
}
