import Foundation
@main
struct LibraryTests {
  static func compareLean(_ lines: String) {
    let now = Date(timeIntervalSince1970: 100)
    var counts = [0, 0, 0, 0, 0, 0, 0, 0]
    for row in lines.split(separator: "\n") {
      let v = row.split(separator: " ")
      func n(_ i: Int) -> Int { Int(v[i])! }
      func b(_ i: Int) -> Bool { Bool(String(v[i]))! }
      switch v[0] {
      case "filterWidth":
        let w = n(2)
        let actual = w == 0 ? n(3) : (ChannelWidth.range(n(1)).contains(w) ? w : 0)
        precondition(actual == n(4), String(row))
        counts[6] += 1
      case "filterDrag":
        precondition(ChannelWidth.resize(n(1), n(2), n(3)) == n(4), String(row))
        counts[7] += 1
      case "bandEdge":
        let band = BandPlan.Band(start: Double(n(1)), end: Double(n(2)), name: "", type: nil)
        precondition((band.window(150,100) != nil) == b(3), String(row))
        counts[5] += 1
      case "historyMenu":
        precondition(TrackMenu.history[counts[3]] == n(1), String(row))
        precondition(TrackMenu.historyTitle(n(1)) == v.dropFirst(2).joined(separator: " "), String(row))
        counts[3] += 1
      case "predictionMenu":
        precondition(TrackMenu.predictions[counts[4]] == n(1), String(row))
        precondition(TrackMenu.predictionTitle(n(1)) == v.dropFirst(2).joined(separator: " "), String(row))
        counts[4] += 1
      case "lock":
        precondition(RadioLibrary.canTune(source: n(1), locked: b(2), scanning: b(3), reconnecting: b(4)) == b(5), String(row))
        counts[0] += 1
      case "usb":
        var retry = USBRecovery()
        for _ in 0..<n(3) {
          retry.failed(now: now, received: true, enabled: true)
          precondition(retry.due(now.addingTimeInterval(16)))
        }
        retry.failed(now: now, received: b(2), enabled: b(1))
        if b(4) { retry.cancel() }
        precondition(retry.attempts == n(5), String(row))
        if n(6) > 0 {
          let due = now.addingTimeInterval(Double(n(6)))
          precondition(!retry.due(due.addingTimeInterval(-0.1)) && retry.due(due), String(row))
        }
        precondition(!retry.due(now.addingTimeInterval(100)), String(row))
        counts[1] += 1
      case "capture":
        // The filename retains the pair. The Rust reader checks the WAV passband.
        let file = URL(fileURLWithPath: "IQ_\(n(1))_WFM_1234_\(n(2)).part0002.wav")
        let parsed = RadioLibrary.dial(file, modes: ["NFM", "WFM"])
        precondition(parsed?.hz == n(2) && parsed?.center == n(1) && parsed?.mode == 1, String(row))
        counts[2] += 1
      default: preconditionFailure("Unexpected Lean case")
      }
    }
    precondition(counts == [40, 72, 54, TrackMenu.history.count, TrackMenu.predictions.count, 42, 56, 56])
    print("Matched Lean against 331 Swift filter, map, tuning, recovery and recording cases")
  }

  static func main() throws {
    let assets = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
      .deletingLastPathComponent().deletingLastPathComponent().appending(path: "assets/bandplans")
    let plans = try FileManager.default.contentsOfDirectory(at: assets, includingPropertiesForKeys: nil)
      .filter { $0.pathExtension == "json" }
    precondition(plans.count == 22)
    var visible = [String]()
    for file in plans {
      let plan = try JSONDecoder().decode(BandPlan.self, from: Data(contentsOf: file))
      precondition(!plan.bands.isEmpty)
      if file.lastPathComponent == "general.json" {
        for hz in [99_900_000, 121_500_000, 146_520_000] {
          visible += plan.bands.filter { $0.window(hz, 1_024_000) != nil }.map { $0.name }
        }
      }
    }
    precondition(visible == ["FM Broadcast", "Air Band Voice", "2m Ham Band"])
    let air = BandPlan.Band(start: 118e6, end: 137e6, name: "Air Band Voice", type: "aviation")
    precondition(air.window(118000000, 1000000)?.0 == 0.5)
    precondition(air.window(137000000, 1000000)?.1 == 0.5)
    precondition(air.window(99900000, 1000000) == nil)
    precondition(BandPlan.bin(99900000, 99900000, 1024000, 1024) == 512)
    precondition(BandPlan.bin(100412000, 99900000, 1024000, 1024) == nil)
    precondition(DecoderSettings(decoder: 0, gain: -1, dcs: 512).valid)
    let titles = TrackMenu.history.map(TrackMenu.historyTitle) + TrackMenu.predictions.map(TrackMenu.predictionTitle)
    precondition(Set(titles).count == 11)
    precondition(TrackMenu.historyTitle(0) == "History dots (Off)")
    precondition(TrackMenu.historyTitle(8) == "History dots (8)")
    precondition(TrackMenu.predictionTitle(0) == "Predicted track (Off)")
    precondition(TrackMenu.predictionTitle(3) == "Predicted track (3 min)")
    precondition(DecoderSettings(decoder: 7, gain: -1, dcs: 0).rate == 2_400_000)
    precondition(DecoderSettings(decoder: 11, gain: -1, dcs: 0).valid)
    precondition(!DecoderSettings(decoder: 12, gain: -1, dcs: 0).valid)
    let profile = DecoderSettings(decoder: 1, gain: 197, dcs: 0)
    let channel = Preset(name: "ADS-B", hz: 1090000000, mode: 0, settings: profile)
    var saved = channel
    saved.bandwidth = 15_000
    var badWidth = saved
    badWidth.bandwidth = 50_001
    let stored = try JSONEncoder().encode([channel, saved, badWidth])
    precondition(RadioLibrary.presets(stored) == [channel, saved])
    precondition(ChannelWidth.edge(1, x: 50, left: 50, right: 200) == -1)
    precondition(ChannelWidth.edge(1, x: 200, left: 50, right: 200) == 1)
    precondition(ChannelWidth.edge(1, x: 120, left: 50, right: 200) == nil)
    precondition(ChannelWidth.edge(3, x: 50, left: 50, right: 200) == nil)
    precondition(ChannelWidth.edge(4, x: 200, left: 50, right: 200) == nil)
    precondition(ChannelWidth.drag(1, 180000, -1, -10, 1024, 1024000) == 200000)
    precondition(ChannelWidth.drag(1, 180000, 1, -10, 1024, 1024000) == 160000)
    precondition(ChannelWidth.drag(3, 2700, 1, 10, 1000, 64000) == 3340)
    precondition(ChannelWidth.drag(4, 2700, -1, -10, 1000, 64000) == 3340)
    precondition(ChannelWidth.drag(6, 500, 1, .infinity, 1000, 64000) == 500)
    precondition(ChannelWidth.drag(2, 10000, 1, 10, 0, 64000) == 10000)
    // Both WFM edges, release without the final preview frame, and mid-gesture reversals.
    for side in [-1, 1] {
      let grip = ChannelWidth.Grip(frequency: 99_900_000, mode: 1, start: 214_000,
                                   side: side, pixels: 1024, span: 1_024_000)
      for i in Array(0...62) + Array((0...62).reversed()) {
        precondition(grip.width(at: -Double(i * side)) == 214_000 - i * 2000)
      }
      precondition(grip.width(at: Double(side) * 500) == 250_000)
      precondition(grip.width(at: -Double(side) * 62) == 90_000)
      precondition(grip.width(at: 0) == 214_000 && grip.frequency == 99_900_000)
    }
    for mode in 0..<8 {
      let range = ChannelWidth.range(mode)
      precondition(ChannelWidth.slider(mode, fraction: -1) == range.lowerBound)
      precondition(ChannelWidth.slider(mode, fraction: 2) == range.upperBound)
      var previousWidth = range.lowerBound
      for x in 0...1024 {
        let current = ChannelWidth.slider(mode, fraction: Double(x) / 1024)
        precondition(range.contains(current) && current >= previousWidth)
        previousWidth = current
      }
    }
    for hz in [90_000, 214_000, 90_000, 214_000] {
      precondition(ChannelWidth.slider(1, fraction: Double(hz-100)/249_900) == hz)
    }
    var bad = channel
    bad.settings?.decoder = 255
    let profileData = try JSONEncoder().encode([channel, bad])
    precondition(RadioLibrary.presets(profileData) == [channel] && profile.rate == 2_000_000)
    precondition(DecoderSettings(decoder: 6, gain: -1, dcs: -19).rate == 1_024_000)
    let a = URL(fileURLWithPath: "/tmp/clip.wav")
    precondition(RadioLibrary.nextPart(a)?.lastPathComponent == "clip.part0002.wav")
    precondition(RadioLibrary.nextPart(RadioLibrary.nextPart(a)!)?.lastPathComponent == "clip.part0003.wav")
    if let cases = ProcessInfo.processInfo.environment["SDR_RS_LEAN_CASES"] {
      compareLean(cases)
    }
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
    precondition(RadioLibrary.drag(7_100_000, 10, 500, 1_024_000, 100) == 7_079_500)
    precondition(RadioLibrary.drag(24_000_000, 20, 500, 1_024_000, 100) == 24_000_000)
    precondition(RadioLibrary.drag(1_766_000_000, -20, 500, 1_024_000, 100) == 1_766_000_000)
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: dir) }
    let file = dir.appendingPathComponent("IQ_24000000_WFM_1234_24012500.wav")
    let side = file.appendingPathExtension("marks")
    try "100\n200 IQ 1880\n300 IQ bad\n400 READ 251\n".write(to: side, atomically: true, encoding: .utf8)
    precondition(RadioLibrary.markers(file) == [100,200,400])
    precondition(RadioLibrary.markerRows(file)[1].1.contains("1880") && RadioLibrary.markerRows(file)[2].1.contains("251 ms"))
    try FileManager.default.removeItem(at: side)
    let part = dir.appendingPathComponent("IQ_99655000_WFM_1234_99900000.part0002.wav")
    precondition(RadioLibrary.dial(part, modes: ["NFM","WFM"])?.0 == 99_900_000)
    for (center, hz) in [(99_655_000, 99_700_000), (100_100_000, 100_100_000), (100_100_000, 99_900_000)] {
      for suffix in ["", ".part0002"] {
        let clip = dir.appendingPathComponent("IQ_\(center)_WFM_1234_\(hz)\(suffix).wav")
        let parsed = RadioLibrary.dial(clip, modes: ["NFM", "WFM"])
        precondition(parsed?.hz == hz && parsed?.center == center && parsed?.mode == 1)
      }
    }
    let old = dir.appendingPathComponent("IQ_99655000_WFM_1234.wav")
    precondition(RadioLibrary.dial(old, modes: ["WFM"])?.hz == 99_900_000)
    for name in ["IQ_99655000_WFM_1234_0", "IQ_99655000_WFM_1234_", "IQ_99655000_WFM_1234_99900000.partbad"] {
      precondition(RadioLibrary.dial(dir.appendingPathComponent(name + ".wav"), modes: ["WFM"]) == nil)
    }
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
    print("iPad band plans, map menu, bookmark, drag, recording and replay status tests passed")
  }
}
