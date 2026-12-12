// Serial successful dossier writes (domain_types.rs) and guarded journal writes
// (store.rs / atomic_io.rs). Does not model concurrent writers or I/O failures.
module human_sovereignty {
  pure val STANCES = Set("Core", "Watch", "TooHard", "Out")

  var draftRev: int
  var judgment: str
  var lastSigned: str
  var journal: List[int]
  var previousJournal: List[int]

  action init = all {
    draftRev' = 0,
    judgment' = "Pending",
    lastSigned' = "Pending",
    journal' = List(),
    previousJournal' = List(),
  }

  action updateDraft = all {
    draftRev' = draftRev + 1,
    judgment' = judgment,
    lastSigned' = lastSigned,
    journal' = journal,
    previousJournal' = previousJournal,
  }

  action signOff(stance: str): bool = all {
    draftRev' = draftRev,
    judgment' = stance,
    lastSigned' = stance,
    journal' = journal,
    previousJournal' = previousJournal,
  }

  action saveJournal(proposed: List[int]): bool = all {
    draftRev' = draftRev,
    judgment' = judgment,
    lastSigned' = lastSigned,
    previousJournal' = journal,
    journal' = if (proposed.length() >= journal.length()
      and proposed.slice(0, journal.length()) == journal) proposed else journal,
  }

  action step = any {
    updateDraft,
    nondet stance = STANCES.oneOf()
    signOff(stance),
    saveJournal(journal.append(journal.length() + 1)),
    saveJournal(List()),
    saveJournal(List(-1)),
  }

  val safety_invariant = all {
    judgment == lastSigned,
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

  run journalRejectsTruncationAndReplacementTest = init
    .then(saveJournal(List(1)))
    .then(saveJournal(List()))
    .expect(safety_invariant and journal == List(1))
    .then(saveJournal(List(-1, 2)))
    .expect(safety_invariant and journal == List(1))
    .then(saveJournal(List(1, 2)))
    .expect(safety_invariant and journal == List(1, 2))
}
