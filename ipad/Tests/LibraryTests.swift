import Foundation
@main
struct LibraryTests {
  static func main() throws {
    let now = Date(timeIntervalSince1970: 100)
    var retry = USBRecovery()
    retry.failed(now: now, received: true, enabled: false)
    precondition(retry.time == nil)
    retry.failed(now: now, received: false, enabled: true)
    precondition(retry.time == nil)
    for (i, wait) in [1,2,4,8,16,16,16,16].enumerated() {
      retry.failed(now: now, received: i == 0, enabled: true)
      precondition(!retry.due(now))
      precondition(retry.due(now.addingTimeInterval(Double(wait))))
      precondition(!retry.due(now.addingTimeInterval(120)))
    }
    retry.failed(now: now, received: false, enabled: true)
    precondition(retry.time == nil)
    retry.cancel()
    retry.failed(now: now, received: true, enabled: true)
    retry.cancel()
    precondition(!retry.due(now.addingTimeInterval(60)) && retry.attempts == 0)
    precondition(RadioLibrary.toHz("99,900") == 99_900_000)
    precondition(RadioLibrary.toHz("nan") == nil && RadioLibrary.toHz("1766.01") == nil)
    let times: [UInt64] = [20000,5000,4999]
    precondition(RadioLibrary.delay(row: 1, times: times, rate: 1000, seconds: 15) == 15000)
    precondition(RadioLibrary.delay(row: 2, times: times, rate: 1000, seconds: 15) == nil)
    precondition(RadioLibrary.delay(row: -1, times: [], rate: 1000, seconds: 15) == nil)
    let valid = Preset(name: "Radio", hz: 99_900_000, mode: 1)
    let invalid = Preset(name: "Invalid", hz: 0, mode: 10)
    let encoded = try JSONEncoder().encode([valid,invalid])
    precondition(RadioLibrary.presets(encoded) == [valid])
    precondition(RadioLibrary.presets(Data()).isEmpty)
    precondition(RadioLibrary.drag(valid.hz, 100, 500, 1_024_000, 100_000) == 99_700_000)
    precondition(RadioLibrary.drag(24_000_000, 20, 500, 1_024_000, 100) == 24_000_000)
    precondition(RadioLibrary.drag(1_766_000_000, -20, 500, 1_024_000, 100) == 1_766_000_000)
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: dir) }
    let file = dir.appendingPathComponent("IQ_24000000_WFM_1234_24012500.wav")
    let part = dir.appendingPathComponent("IQ_99655000_WFM_1234_99900000.part0002.wav")
    precondition(RadioLibrary.dial(part, modes: ["NFM","WFM"])?.0 == 99_900_000)
    try Data().write(to: file)
    precondition(RadioLibrary.allowed(file, in: dir, active: nil))
    precondition(!RadioLibrary.allowed(file, in: dir, active: file))
    precondition(!RadioLibrary.allowed(file, in: dir.deletingLastPathComponent(), active: nil))
    precondition(RadioLibrary.dial(file, modes: ["NFM","WFM"])?.0 == 24_012_500)
    precondition(RadioLibrary.dial(file, modes: ["NFM"]) == nil)
    for iq in [false, true] {
      let writing = ReplaySave.writing(iq: iq)
      precondition(writing.busy && writing.message.contains(iq ? "I/Q" : "audio"))
      precondition(writing.update(result: 0, error: "", stopped: false) == writing)
      let saved = writing.update(result: 1, error: "", stopped: true)
      precondition(saved == .saved(iq: iq) && !saved.busy && saved.message.contains("Recordings"))
      precondition(writing.update(result: 0, error: "", stopped: true) == .failed("Reception stopped."))
      let failure = writing.update(result: 2, error: "No replay samples yet", stopped: false)
      precondition(!failure.busy && failure.message.contains("No replay samples yet"))
      precondition(failure.update(result: 1, error: "", stopped: false) == failure)
    }
    print("iPad bookmark, drag, recording and replay status tests passed")
  }
}
