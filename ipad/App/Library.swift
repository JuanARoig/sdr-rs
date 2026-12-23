import Foundation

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

struct Preset: Codable, Equatable, Identifiable {
  var id = UUID()
  var name: String
  var hz: Int
  var mode: Int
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
      limits.contains($0.hz) && (0..<8).contains($0.mode)
    }
  }
  static func drag(_ start: Int, _ delta: Double, _ width: Double, _ span: Int, _ step: Int) -> Int {
    guard width > 0, step > 0, delta.isFinite else { return start }
    let steps = (max(-1, min(1, delta / width)) * Double(span) / Double(step)).rounded()
    return max(limits.lowerBound, min(limits.upperBound, start - Int(steps) * step))
  }
  static func allowed(_ file: URL, in dir: URL, active: URL?) -> Bool {
    let resolved = file.resolvingSymlinksInPath().standardizedFileURL
    return file.pathExtension.lowercased() == "wav"
      && resolved.deletingLastPathComponent().path == dir.resolvingSymlinksInPath().standardizedFileURL.path
      && resolved != active?.resolvingSymlinksInPath().standardizedFileURL
      && (try? file.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true
  }
  static func dial(_ url: URL, modes: [String]) -> (Int, Int)? {
    let parts = url.deletingPathExtension().lastPathComponent.split(separator: "_")
    guard parts.count >= 4, parts[0] == "IQ", let center = Int(parts[1]),
      limits.contains(center), let mode = modes.firstIndex(of: String(parts[2])) else { return nil }
    let hz = parts.count > 4 ? parts[4].split(separator: ".").first.flatMap { Int($0) } : center + 245_000
    guard let hz, limits.contains(hz), max(limits.lowerBound, hz - 245_000) == center else { return nil }
    return (hz,mode)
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
  private var items: [Preset] { RadioLibrary.presets(stored) }
  private func save(_ values: [Preset]) {
    if let data = try? JSONEncoder().encode(values) { stored = data }
  }

  var body: some View {
    NavigationStack {
      List {
        Section("\(rx.mhz) MHz \(Receiver.modes[rx.mode])") {
          TextField("Station name", text: $name)
          Button("Save channel") {
            let label = name.trimmingCharacters(in: .whitespacesAndNewlines)
            var list = items
            list.removeAll { $0.hz == rx.hz && $0.mode == rx.mode }
            list.append(Preset(name: label.isEmpty ? rx.station : label, hz: rx.hz, mode: rx.mode))
            save(list)
            name = ""
          }
        }
        ForEach(items) { item in
          Button {
            rx.mode = item.mode
            rx.tune(item.hz)
            dismiss()
          } label: {
            HStack {
              Text(item.name)
              Spacer()
              Text(String(format: "%.6f MHz  %@", Double(item.hz)/1e6, Receiver.modes[item.mode]))
                .monospacedDigit()
            }
          }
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
  @State private var player: AVAudioPlayer?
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
  private func play(_ file: URL) {
    guard !rx.active, RadioLibrary.allowed(file, in: folder, active: rx.recording) else { return }
    let stop = player?.url == file && player?.isPlaying == true
    player?.stop()
    player = nil
    if stop { return }
    if let (hz, mode) = RadioLibrary.dial(file, modes: Receiver.modes) {
      rx.source = 2
      rx.mode = mode
      rx.tune(hz)
      rx.start(replay: file)
      dismiss()
    } else if file.lastPathComponent.hasPrefix("Audio_") {
      do {
        player = try AVAudioPlayer(contentsOf: file)
        if player?.play() != true { message = "Could not play this file." }
      } catch { message = error.localizedDescription }
    }
  }
  @ViewBuilder private func row(_ file: URL) -> some View {
    VStack(alignment: .leading) {
      Text(file.lastPathComponent).font(.callout.monospaced())
      HStack {
        if RadioLibrary.dial(file, modes: Receiver.modes) != nil {
          Button("Replay I/Q") { play(file) }
        } else if file.lastPathComponent.hasPrefix("Audio_") {
          Button(player?.url == file && player?.isPlaying == true ? "Stop" : "Play") { play(file) }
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
        .onDisappear { player?.stop() }
        .alert("Delete recording?", isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }), presenting: deleting) { file in
          Button("Delete", role: .destructive) {
            if !rx.active && RadioLibrary.allowed(file, in: folder, active: rx.recording) {
              if player?.url == file { player?.stop(); player = nil }
              do { try FileManager.default.removeItem(at: file); refresh() }
              catch { message = error.localizedDescription }
            }
          }
          Button("Cancel", role: .cancel) {}
        } message: { file in Text(file.lastPathComponent) }
    }
  }
}
#endif
