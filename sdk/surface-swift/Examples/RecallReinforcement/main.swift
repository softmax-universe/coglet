// Compile with the two SDK source files as shown in RecallReinforcement.md.
// Inputs stand for data already authorized by the caller. No provider is used.
let empty = RecallReinforcementBatch()
let initialized = try RecallReinforcement.initialize(
    empty, id: "episode", text: "weekly owner review", kind: .episode, nowMS: 0)
let selected = try RecallSelection.select(initialized.records.map(\.selectionRecord), query:
    RecallQuery(text: "owner", nowMS: 0, seed: 42))
precondition(selected.count == 1)
precondition(initialized.records[0].uses == 0) // Selection is not use.
let next = try RecallReinforcement.touch(
    initialized, ids: selected.map { $0.record.id }, nowMS: 10 * RecallReinforcement.dayMS)
precondition(initialized.records[0].stabilityMS == RecallReinforcement.dayMS)
precondition(next.records[0].stabilityMS == 673_862_544)
precondition(next.records[0].uses == 1)
print("episode: chance at ten days = \(RecallSelection.chancePPM(elapsedMS: 10 * RecallReinforcement.dayMS, stabilityMS: RecallReinforcement.dayMS)) ppm")
print("explicit touch: stability = \(next.records[0].stabilityMS) ms, uses = \(next.records[0].uses)")
