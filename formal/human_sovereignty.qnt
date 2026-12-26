// Models dossier writes (domain_types.rs) and guarded journal writes
// (store/mod.rs / atomic_io.rs) under per-file advisory locking (`with_dossier_lock`,
// `with_journal_lock`), including concurrent AI-draft vs human-judgment interleavings.
module human_sovereignty {
  pure val STANCES = Set("Core", "Watch", "TooHard", "Out")

  var draftRev: int
  var judgment: str
  var lastSigned: str
  var dossierLock: str
  var aiCapturedJudgment: str
  var journal: List[int]
  var previousJournal: List[int]

  action init = all {
    draftRev' = 0,
    judgment' = "Pending",
    lastSigned' = "Pending",
    dossierLock' = "None",
    aiCapturedJudgment' = "Pending",
    journal' = List(),
    previousJournal' = List(),
  }

  // Serial single-step AI draft write (convenience shorthand when unlocked).
  action updateDraft = all {
    dossierLock == "None",
    draftRev' = draftRev + 1,
    judgment' = judgment,
    lastSigned' = lastSigned,
    dossierLock' = "None",
    aiCapturedJudgment' = aiCapturedJudgment,
    journal' = journal,
    previousJournal' = previousJournal,
  }

  // Phase 1 of locked AI draft write (`with_dossier_lock` + `load_dossier`).
  action beginAiDraft = all {
    dossierLock == "None",
    draftRev' = draftRev,
    judgment' = judgment,
    lastSigned' = lastSigned,
    dossierLock' = "AiDraft",
    aiCapturedJudgment' = judgment,
    journal' = journal,
    previousJournal' = previousJournal,
  }

  // Phase 2 of locked AI draft write (`apply_to` + `save_dossier_unlocked` + unlock).
  action commitAiDraft = all {
    dossierLock == "AiDraft",
    draftRev' = draftRev + 1,
    judgment' = aiCapturedJudgment,
    lastSigned' = lastSigned,
    dossierLock' = "None",
    aiCapturedJudgment' = aiCapturedJudgment,
    journal' = journal,
    previousJournal' = previousJournal,
  }

  // Locked human sign-off (`with_dossier_lock` + `save_human_judgment`): cannot
  // interleave mid-critical-section with an active AI draft lock holder.
  action signOff(stance: str): bool = all {
    dossierLock == "None",
    draftRev' = draftRev,
    judgment' = stance,
    lastSigned' = stance,
    dossierLock' = "None",
    aiCapturedJudgment' = aiCapturedJudgment,
    journal' = journal,
    previousJournal' = previousJournal,
  }

  // Locked append-only decision journal write (`with_journal_lock` + `verify_journal_append_only`).
  action saveJournal(proposed: List[int]): bool = all {
    draftRev' = draftRev,
    judgment' = judgment,
    lastSigned' = lastSigned,
    dossierLock' = dossierLock,
    aiCapturedJudgment' = aiCapturedJudgment,
    previousJournal' = journal,
    journal' = if (proposed.length() >= journal.length()
      and proposed.slice(0, journal.length()) == journal) proposed else journal,
  }

  action step = any {
    updateDraft,
    beginAiDraft,
    commitAiDraft,
    nondet stance = STANCES.oneOf()
    signOff(stance),
    saveJournal(journal.append(journal.length() + 1)),
    saveJournal(List()),
    saveJournal(List(-1)),
  }

  val safety_invariant = all {
    judgment == lastSigned,
    dossierLock == "AiDraft" implies aiCapturedJudgment == lastSigned,
    journal.length() >= previousJournal.length(),
    previousJournal.indices().forall(i => journal[i] == previousJournal[i]),
  }

  run aiEditsPreserveTheLatestHumanStanceTest = init
    .then(updateDraft)
    .expect(judgment == "Pending")
    .then(signOff("Core"))
    .then(updateDraft)
    .then(signOff("Watch"))
    .then(updateDraft)
    .expect(safety_invariant and judgment == "Watch" and draftRev == 3)

  run concurrentAiDraftLockPreventsStaleJudgmentOverwriteTest = init
    .then(signOff("Core"))
    .then(beginAiDraft)
    .then(commitAiDraft)
    .expect(safety_invariant and judgment == "Core" and draftRev == 1)
    .then(signOff("Watch"))
    .then(beginAiDraft)
    .then(commitAiDraft)
    .expect(safety_invariant and judgment == "Watch" and draftRev == 2)

  run journalRejectsTruncationAndReplacementTest = init
    .then(saveJournal(List(1)))
    .then(saveJournal(List()))
    .expect(safety_invariant and journal == List(1))
    .then(saveJournal(List(-1, 2)))
    .expect(safety_invariant and journal == List(1))
    .then(saveJournal(List(1, 2)))
    .expect(safety_invariant and journal == List(1, 2))
}
