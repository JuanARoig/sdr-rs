import Foundation

struct BandPlan: Decodable {
  struct Band: Decodable {
    let start, end: Double
    let name: String
    let type: String?

    // Coordinates in the visible window, including partially visible bands.
    func window(_ center: Int, _ span: Int) -> (Double, Double)? {
      guard span > 0, start >= 0, end > start else { return nil }
      let a = max(0, 0.5 + (start - Double(center)) / Double(span))
      let b = min(1, 0.5 + (end - Double(center)) / Double(span))
      return a < b ? (a, b) : nil
    }
  }
  let bands: [Band]

  static func bin(_ hz: Int, _ capture: Int, _ rate: Int, _ count: Int) -> Int? {
    guard rate > 0, count > 0 else { return nil }
    let index = (0.5 + (Double(hz) - Double(capture)) / Double(rate)) * Double(count)
    return index >= 0 && index < Double(count) ? min(count-1, Int(index.rounded())) : nil
  }
}

enum TrackMenu {
  static let history = [0, 4, 8, 12, 24]
  static let predictions = Array(0...5)

  static func historyTitle(_ count: Int) -> String {
    let value = count == 0 ? "Off" : String(count)
    return "History dots (\(value))"
  }

  static func predictionTitle(_ minutes: Int) -> String {
    let value = minutes == 0 ? "Off" : "\(minutes) min"
    return "Predicted track (\(value))"
  }
}

enum ReplaySave: Equatable {
  case idle, writing(iq: Bool), saved(iq: Bool), failed(String)

  var busy: Bool {
    if case .writing = self { return true }
    return false
  }

  var message: String {
    switch self {
    case .idle: return ""
    case .writing(let iq): return iq ? "Saving I/Q…" : "Saving audio…"
    case .saved(let iq): return iq ? "I/Q saved to Recordings" : "Audio saved to Recordings"
    case .failed(let error): return "Couldn’t save replay. \(error)"
    }
  }

  func update(result: UInt8, error: String, stopped: Bool) -> Self {
    guard case .writing(let iq) = self else { return self }
    switch result {
    case 1: return .saved(iq: iq)
    case 2: return .failed(error)
    default: return stopped ? .failed("Reception stopped.") : self
    }
  }
}

// Mode order follows Receiver.modes. The Lean comparisons check these limits against Rust.
enum ChannelWidth {
  static func range(_ mode: Int) -> ClosedRange<Int> {
    switch mode {
    case 0: return 100...50_000
    case 1: return 100...250_000
    case 6: return 50...46_000
    case 7: return 100...192_000
    default: return 100...46_000
    }
  }

  static func step(_ mode: Int) -> Int {
    switch mode {
    case 1, 7: return 1000
    case 0, 2: return 100
    default: return 10
    }
  }

  static func label(_ value: Int) -> String {
    if value < 1000 { return "\(value) Hz" }
    return (Double(value) / 1000).formatted(.number.precision(.fractionLength(0...3))) + " kHz"
  }

  // An SSB filter has one free edge. Other filters expand around the dial.
  static func edge(_ mode: Int, x: Double, left: Double, right: Double) -> Int? {
    let a = abs(x-left), b = abs(x-right)
    if mode != 3 && a <= 22 && (mode == 4 || a < b) { return -1 }
    if mode != 4 && b <= 22 { return 1 }
    return nil
  }

  // Resolve every event against the original grip, including reversals and clamped drags.
  struct Grip {
    let frequency, mode, start, side: Int
    let pixels: Double
    let span: Int

    func width(at dx: Double) -> Int {
      ChannelWidth.drag(mode, start, side, dx, pixels, span)
    }
  }

  static func slider(_ mode: Int, fraction: Double) -> Int {
    let bounds = range(mode), tick = step(mode)
    let part = fraction.isFinite ? min(1, max(0, fraction)) : 0
    let hz = Double(bounds.lowerBound) + part * Double(bounds.upperBound - bounds.lowerBound)
    return min(bounds.upperBound, max(bounds.lowerBound, Int((hz / Double(tick)).rounded()) * tick))
  }

  static func resize(_ mode: Int, _ start: Int, _ outward: Int) -> Int {
    let limits = range(mode)
    let delta = min(limits.upperBound, max(-limits.upperBound, outward))
    return min(limits.upperBound, max(limits.lowerBound, start + delta * (mode == 3 || mode == 4 ? 1 : 2)))
  }

  static func drag(_ mode: Int, _ start: Int, _ edge: Int, _ dx: Double, _ width: Double, _ span: Int) -> Int {
    guard width > 0, span > 0, dx.isFinite else { return start }
    let hz = min(1, max(-1, dx / width)) * Double(span)
    let tick = step(mode)
    let outward = Int((hz / Double(tick)).rounded()) * tick * edge
    return resize(mode, start, outward)
  }
}
struct DecoderSettings: Codable, Equatable {
  var decoder: UInt8
  var gain: Int
  var dcs: Int16
  var rate: Int { decoder == 7 ? 2_400_000 : (decoder == 1 ? 2_000_000 : 1_024_000) }
  var valid: Bool { decoder <= 11 && (-1...496).contains(gain) && (-511...512).contains(dcs) }
}

struct Preset: Codable, Equatable, Identifiable {
  var id = UUID()
  var name: String
  var hz: Int
  var mode: Int
  var settings: DecoderSettings?
  var bandwidth: Int?
}

struct USBRecovery {
  private(set) var attempts = 0
  private(set) var time: Date?
  mutating func cancel() { attempts = 0; time = nil }
  mutating func failed(now: Date, received: Bool, enabled: Bool) {
    time = nil
    guard enabled, received || attempts > 0, attempts < 8 else { return }
    time = now.addingTimeInterval(Double(1 << min(4, attempts)))
    attempts += 1
  }
  mutating func due(_ now: Date) -> Bool {
    guard let time, now >= time else { return false }
    self.time = nil
    return true
  }
}

enum RadioLibrary {
  static func markers(_ file: URL) -> [UInt32] {
    markerRows(file).map { $0.0 }
  }
  static func markerRows(_ file: URL) -> [(UInt32, String)] {
    let url = file.appendingPathExtension("marks")
    guard let values = try? url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey]),
          values.isRegularFile == true, values.isSymbolicLink != true, (values.fileSize ?? 12289) <= 12288,
          let text = try? String(contentsOf: url, encoding: .utf8) else { return [] }
    return text.split(separator: "\n").prefix(256).compactMap { line in
      let fields = line.split(separator: " ")
      guard let first = fields.first, let ms = UInt32(first) else { return nil }
      if fields.count == 1 { return (ms, "") }
      guard fields.count == 3, let n = UInt64(fields[2]) else { return nil }
      if fields[1] == "IQ" { return (ms, "   \(n) lost I/Q samples") }
      guard fields[1] == "READ" else { return nil }
      return (ms, n == 0 ? "   Input interrupted" : "   Slow input (\(n) ms)")
    }
  }

  static func nextPart(_ file: URL) -> URL? {
    let stem = file.deletingPathExtension().lastPathComponent
    var n: UInt32 = 2
    var base = stem
    if let suffix = stem.range(of: ".part", options: .backwards) {
      let digits = stem[suffix.upperBound...]
      if digits.count >= 4, let part = UInt32(digits) {
        guard part < UInt32.max else { return nil }
        n = part + 1
        base = String(stem[..<suffix.lowerBound])
      }
    }
    return file.deletingLastPathComponent().appendingPathComponent(base + String(format: ".part%04u.wav", n))
  }
  static func canTune(source: Int, locked: Bool, scanning: Bool, reconnecting: Bool) -> Bool {
    (source == 0 || source >= 3) && !locked && !scanning && !reconnecting
  }
  static func toHz(_ text: String) -> UInt32? {
    guard let mhz = Double(text.replacingOccurrences(of: ",", with: ".")),
          (24...1766).contains(mhz) else { return nil }
    return UInt32((mhz * 1e6).rounded())
  }
  static func delay(row: Int, times: [UInt64], rate: Int, seconds: Int) -> UInt32? {
    guard rate > 0, seconds > 0, times.indices.contains(row), times[row] <= times[0] else { return nil }
    let pairs = times[0] - times[row]
    guard pairs <= UInt64(rate) * UInt64(seconds) else { return nil }
    return UInt32(pairs * 1000 / UInt64(rate))
  }
  static let limits = 24_000_000...1_766_000_000
  static func presets(_ bytes: Data) -> [Preset] {
    ((try? JSONDecoder().decode([Preset].self, from: bytes)) ?? []).filter {
      limits.contains($0.hz) && (0..<8).contains($0.mode) && ($0.settings?.valid ?? true)
        && ($0.bandwidth == nil || ChannelWidth.range($0.mode).contains($0.bandwidth ?? 0))
    }
  }
  static func drag(_ start: Int, _ delta: Double, _ width: Double, _ span: Int, _ step: Int) -> Int {
    guard width > 0, step > 0, delta.isFinite else { return start }
    let steps = (max(-1, min(1, delta / width)) * Double(span) / Double(step)).rounded()
    let band = start < limits.lowerBound ? 500_000...28_800_000 : limits
    return max(band.lowerBound, min(band.upperBound, start - Int(steps) * step))
  }
  static func allowed(_ file: URL, in dir: URL, active: URL?) -> Bool {
    let resolved = file.resolvingSymlinksInPath().standardizedFileURL
    return file.pathExtension.lowercased() == "wav"
      && resolved.deletingLastPathComponent().path == dir.resolvingSymlinksInPath().standardizedFileURL.path
      && resolved != active?.resolvingSymlinksInPath().standardizedFileURL
      && (try? file.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true
  }
  static func dial(_ url: URL, modes: [String]) -> (hz: Int, mode: Int, center: Int)? {
    let stem = url.deletingPathExtension().lastPathComponent
    let sections = stem.components(separatedBy: ".part")
    guard sections.count == 1 || (sections.count == 2 && (UInt32(sections[1]) ?? 0) >= 2) else { return nil }
    let parts = sections[0].split(separator: "_", omittingEmptySubsequences: false)
    guard (4...5).contains(parts.count), !parts[3].isEmpty, parts[0] == "IQ", let center = Int(parts[1]),
      limits.contains(center), let mode = modes.firstIndex(of: String(parts[2])) else { return nil }
    // Older clips omitted the dial. A scan can use either side of the center.
    let hz = parts.count == 5 ? Int(parts[4]) : center + 245_000
    guard let hz, limits.contains(hz) else { return nil }
    return (hz, mode, center)
  }
}

#if os(iOS)
import SwiftUI
import AVFoundation

struct Bookmarks: View {
  @ObservedObject var rx: Receiver
  @Environment(\.dismiss) var dismiss
  @AppStorage("radioBookmarks") private var stored = Data()
  @State private var name = ""
  @State private var includeDecoder = false
  private var items: [Preset] { RadioLibrary.presets(stored) }
  private func save(_ values: [Preset]) {
    if let data = try? JSONEncoder().encode(values) { stored = data }
  }

  var body: some View {
    NavigationStack {
      List {
        Section("\(rx.mhz) MHz \(Receiver.modes[rx.mode])") {
          TextField("Station name", text: $name)
          Toggle("Save decoder, gain and DCS", isOn: $includeDecoder)
          Button("Save channel") {
            let label = name.trimmingCharacters(in: .whitespacesAndNewlines)
            var list = items
            list.removeAll { $0.hz == rx.hz && $0.mode == rx.mode }
            let options = DecoderSettings(decoder: rx.decoder, gain: rx.gain, dcs: rx.mode == 0 ? rx.dcs : 0)
            list.append(Preset(name: label.isEmpty ? rx.station : label, hz: rx.hz, mode: rx.mode,
                               settings: includeDecoder ? options : nil, bandwidth: rx.bandwidth))
            save(list)
            name = ""
          }
        }
        if !rx.activity.isEmpty {
          Section("Scan history") {
            ForEach(rx.activity) { hit in
              HStack {
                Text("\(hit.hz) Hz \(Receiver.modes[hit.mode])")
                Spacer()
                Button("Tune") { rx.mode = hit.mode; rx.tune(hit.hz); dismiss() }
                Button("Bookmark") { save(items.filter { $0.hz != hit.hz || $0.mode != hit.mode } + [hit]) }
              }.buttonStyle(.borderless)
            }
          }
        }
        ForEach(items) { item in
          Button {
            guard rx.tunable else { return }
            if let preset = item.settings {
              guard !rx.active else { return }
              rx.decoder = preset.decoder
              rx.dcs = preset.dcs
              rx.gain = preset.gain
              rx.sampleRate = preset.rate
              rx.plot = nil
              rx.decoded = ""
            }
            rx.mode = item.mode
            rx.recallWidth(item.bandwidth)
            if rx.hz == item.hz { rx.adjust() } else { rx.tune(item.hz) }
            dismiss()
          } label: {
            HStack {
              VStack(alignment: .leading) {
                Text(item.name)
                if item.settings == nil, let width = item.bandwidth {
                  Text(ChannelWidth.label(width)).font(.caption)
                }
                if let preset = item.settings {
                  Text("\(Receiver.decoders[Int(preset.decoder)])   \(preset.rate) S/s   \(ChannelWidth.label(item.bandwidth ?? Receiver.widths[item.mode]))").font(.caption)
                  if rx.active { Text("Stop to recall decoder settings").font(.caption) }
                }
              }
              Spacer()
              Text(String(format: "%.6f MHz  %@", Double(item.hz)/1e6, Receiver.modes[item.mode]))
                .monospacedDigit()
            }
          }.disabled(item.settings != nil && rx.active)
        }.onDelete { offsets in
          var list = items
          list.remove(atOffsets: offsets)
          save(list)
        }
      }.navigationTitle("Bookmarks")
        .toolbar { EditButton(); Button("Done") { dismiss() } }
    }
  }
}

struct Recordings: View {
  @ObservedObject var rx: Receiver
  @Environment(\.dismiss) var dismiss
  @State private var files: [URL] = []
  @State private var deleting: URL?
  @State private var player: AVQueuePlayer?
  @State private var playing: URL?
  private func stopPlaying() {
    player?.pause()
    player?.removeAllItems()
    player = nil
    playing = nil
  }
  private func queueNext() {
    guard let player else { return }
    guard let current = player.items().last, let asset = current.asset as? AVURLAsset else { stopPlaying(); return }
    guard player.items().count < 2, let next = RadioLibrary.nextPart(asset.url),
      RadioLibrary.allowed(next, in: folder, active: rx.recording),
      FileManager.default.fileExists(atPath: next.path) else { return }
    player.insert(AVPlayerItem(url: next), after: current)
  }
  @State private var message = ""
  private var folder: URL { URL.documentsDirectory }
  private func refresh() {
    do {
      let rows = try FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: [.contentModificationDateKey], options: .skipsHiddenFiles)
      files = rows.filter { RadioLibrary.allowed($0, in: folder, active: rx.recording) }.sorted {
        let a = try? $0.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate
        let b = try? $1.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate
        return (a ?? .distantPast) > (b ?? .distantPast)
      }
    } catch { message = error.localizedDescription }
  }
  private func play(_ file: URL, from marker: UInt32? = nil) {
    guard !rx.active, RadioLibrary.allowed(file, in: folder, active: rx.recording) else { return }
    let stop = playing == file && marker == nil
    stopPlaying()
    if stop { return }
    if let saved = RadioLibrary.dial(file, modes: Receiver.modes) {
      guard !rx.locked else { message = "Unlock tuning to replay I/Q."; return }
      rx.source = 2
      rx.mode = saved.mode
      rx.tune(saved.hz)
      rx.start(replay: file, replayCenter: saved.center, marker: marker ?? 0)
      dismiss()
    } else if file.lastPathComponent.hasPrefix("Audio_") {
      playing = file
      player = AVQueuePlayer(items: [AVPlayerItem(url: file)])
      if let ms = marker {
        player?.seek(to: CMTime(value: Int64(ms), timescale: 1000), toleranceBefore: .zero, toleranceAfter: .zero)
      }
      queueNext()
      player?.play()
    }
  }
  @ViewBuilder private func row(_ file: URL) -> some View {
    VStack(alignment: .leading) {
      Text(file.lastPathComponent).font(.callout.monospaced())
      HStack {
        if RadioLibrary.dial(file, modes: Receiver.modes) != nil {
          Button("Replay I/Q") { play(file) }
        } else if file.lastPathComponent.hasPrefix("Audio_") {
          Button(playing == file ? "Stop" : "Play") { play(file) }
        }
        let markers = RadioLibrary.markerRows(file)
        if !markers.isEmpty {
          Menu("Jump to marker") {
            ForEach(markers.indices, id: \.self) { i in
              let label = markers[i].1
              Button(String(format: "%d   %.3f s", i+1, Double(markers[i].0)/1000) + label) { play(file, from: markers[i].0) }
            }
          }
        }
        ShareLink(item: file)
        Spacer()
        Button("Delete", role: .destructive) { deleting = file }
      }.buttonStyle(.borderless)
    }
  }
  var body: some View {
    NavigationStack {
      List {
        if !message.isEmpty { Text(message).foregroundStyle(.orange) }
        if files.isEmpty { Text("No recordings") }
        ForEach(files, id: \.self) { file in row(file) }
      }.navigationTitle("Recordings")
        .toolbar { Button("Done") { dismiss() } }
        .onAppear { refresh() }
        .onDisappear { stopPlaying() }
        .onReceive(NotificationCenter.default.publisher(for: .AVPlayerItemDidPlayToEndTime)) { _ in
          Task { @MainActor in await Task.yield(); queueNext() }
        }
        .onReceive(NotificationCenter.default.publisher(for: .AVPlayerItemFailedToPlayToEndTime)) { _ in
          if playing != nil { message = "Could not play this file."; stopPlaying() }
        }
        .alert("Delete recording?", isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }), presenting: deleting) { file in
          Button("Delete", role: .destructive) {
            if !rx.active && RadioLibrary.allowed(file, in: folder, active: rx.recording) {
              if player != nil { stopPlaying() }
              do { try FileManager.default.removeItem(at: file)
                if !RadioLibrary.markers(file).isEmpty {
                  try FileManager.default.removeItem(at: file.appendingPathExtension("marks"))
                }
                refresh() }
              catch { message = error.localizedDescription }
            }
          }
          Button("Cancel", role: .cancel) {}
        } message: { file in Text(file.lastPathComponent) }
    }
  }
}
#endif
