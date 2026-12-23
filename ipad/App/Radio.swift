import AVFoundation
import Combine
import SwiftUI

@main
struct SDRApp: App {
  var body: some Scene {
    WindowGroup { ReceiverView() }
  }
}

@MainActor
final class Receiver: ObservableObject {
  static let modes = ["NFM", "WFM", "AM", "USB", "LSB", "DSB", "CW", "RAW"]
  static let widths = [12500, 180000, 10000, 2700, 2700, 5400, 500, 40000]
  @Published var mode = 1
  @Published var source = 0
  @Published var address = ""
  @Published var second = false
  @Published var secondaryMode = 0
  @Published var secondaryOffset = -245000
  @Published var secondaryVolume = 0.2
  @Published var secondaryLevel: Float = -140
  @Published var sampleRate = 1_024_000
  var tunable: Bool { source == 0 || source == 3 || source == 4 }
  @Published var hz = 99_900_000
  @Published var volume = 0.45
  @Published var muted = false
  @Published var gain = -1
  @Published var state: UInt32 = 0
  @Published var level: Float = -140
  @Published var samples: UInt64 = 0
  @Published var station = ""
  @Published var message = ""
  @Published var trace = Trace()
  @Published var recording: URL?
  @Published var replaySave: ReplaySave = .idle
  #if DEBUG
    private var lastLog: UInt64 = 0
  #endif
  private var data = Readout()
  private var usingAudio = false
  private var notice = ""
  private var audioSession: AVAudioSession { .sharedInstance() }
  var active: Bool { state != 0 }
  var mhz: String { String(format: "%.6f", Double(hz) / 1e6) }
  var dial: Dial {
    Dial(hz: UInt32(hz), mode: UInt32(mode), volume: muted ? 0 : Float(volume), gain: Int32(gain),
         relative: Int32(secondaryOffset), secondary_mode: second ? UInt32(secondaryMode) : UInt32.max,
         secondary_level: muted ? 0 : Float(secondaryVolume))
  }
  var status: String {
    if state == 1 { return "Opening" }
    if state == 3 { return "Stopping" }
    if state == 0 { return "Idle" }
    if samples == 0 { return "Waiting for samples" }
    if source >= 3 { return "Network" }
    return source == 0 ? "USB live" : (source == 1 ? "Demo" : "Replay")
  }

  func start(replay: URL? = nil, audio: Bool = true) {
    guard !active else { return }
    data = Readout()
    message = ""
    notice = ""
    station = ""
    samples = 0
    trace = Trace()
    if audio {
      do {
        try audioSession.setCategory(.playback, mode: .default)
        try audioSession.setPreferredSampleRate(48000)
        try audioSession.setActive(true)
        usingAudio = true
      } catch {
        message = error.localizedDescription
        return
      }
    }
    let ok: Bool
    if let url = replay {
      ok = url.path.withCString { sdr_begin(2, dial, audio, $0) }
    } else {
      if source >= 3 {
        ok = address.withCString { sdr_begin(UInt32(source), dial, audio, $0) }
      } else { ok = sdr_begin(UInt32(source), dial, audio, nil) }
    }
    if ok { state = 1 }
    poll()
    if !ok { deactivate() }
  }

  func stop() {
    guard active else { return }
    sdr_stop()
    state = 3
  }

  private func deactivate() {
    if usingAudio {
      try? audioSession.setActive(false, options: .notifyOthersOnDeactivation)
      usingAudio = false
    }
    recording = nil
  }

  func tune(_ newHz: Int) {
    guard (24_000_000...1_766_000_000).contains(newHz) else {
      message = "Tune between 24 and 1766 MHz."
      return
    }
    guard hz != newHz else { return }
    hz = newHz
    message = ""
    trace = Trace()
    station = ""
    adjust()
  }

  func adjust(gainChanged: Bool = false) {
    if active && state != 3 { _ = sdr_adjust(dial, gainChanged) }
  }

  func record(baseband: Bool, history: Bool = false) {
    if !history && recording != nil {
      if sdr_record(nil, false) { recording = nil }
      return
    }
    let kind = baseband ? "IQ" : "Audio"
    let frequency = baseband ? Int(sdr_capture_center(UInt32(hz))) : hz
    let suffix = baseband ? "_\(hz)" : ""
    let filename = "\(kind)_\(frequency)_\(Self.modes[mode])_\(Int(Date().timeIntervalSince1970 * 1000))\(suffix).wav"
    let url = URL.documentsDirectory.appending(path: filename)
    if history {
      guard !replaySave.busy else { return }
      replaySave = .writing(iq: baseband)
      if !url.path.withCString({ sdr_save_history($0, baseband) }) {
        replaySave = .failed("Check that the receiver is running.")
      }
      return
    }
    if url.path.withCString({ sdr_record($0, baseband) }) { recording = url }
  }

  func poll() {
    let wasActive = active
    let changed = sdr_poll(&data)
    if state != data.state { state = data.state }
    if replaySave.busy && (data.replay_result != 0 || state == 0) {
      let error = withUnsafeBytes(of: &data.replay_error) {
        String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self)
      }
      replaySave = replaySave.update(result: data.replay_result, error: error, stopped: state == 0)
    }
    if data.rate > 0 && sampleRate != Int(data.rate) { sampleRate = Int(data.rate) }
    if changed {
      secondaryLevel = data.second_level
      let row = withUnsafeBytes(of: &data.bins) { Array($0.bindMemory(to: Float.self)) }
      trace.push(row)
      level = data.level.isFinite ? data.level : -140
      station = withUnsafeBytes(of: &data.station) {
        String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self)
      }
    }
    if !data.recording && recording != nil { recording = nil }
    if samples != data.samples { samples = data.samples }
    #if targetEnvironment(simulator)
      if ProcessInfo.processInfo.arguments.contains("--network-pair") && samples >= 1_024_000 && secondaryLevel > -125 && level > -125 {
        let url = URL.documentsDirectory.appending(path: "network-pair.txt")
        if !FileManager.default.fileExists(atPath: url.path) {
          try? "\(samples) \(level) \(secondaryLevel) \(sampleRate)".write(to: url, atomically: true, encoding: .utf8)
        }
      }
    #endif
    let note = withUnsafeBytes(of: &data.message) {
      String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self)
    }
    if note != notice {
      notice = note
      message = note
    }
    #if DEBUG
      if samples < lastLog { lastLog = 0 }
      if samples - lastLog >= 5_120_000 || (wasActive && !active) {
        let summary =
          "sdr-rs source=\(source) frequency=\(hz) state=\(state) samples=\(samples) level=\(level) station=\(station) \(notice)\n"
        FileHandle.standardError.write(Data(summary.utf8))
        lastLog = samples
      }
    #endif
    if wasActive && !active { deactivate() }
  }
}

struct ReceiverView: View {
  @StateObject private var rx = Receiver()
  @Environment(\.scenePhase) private var phase
  @State private var edit = false
  @State private var input = ""
  @State private var step = 100000
  @State private var showHelp = false
  @State private var showBookmarks = false
  @State private var showRecordings = false
  @State private var showReplay = false
  @AppStorage("historySeconds") private var history = 0
  @AppStorage("historyIQ") private var historyIQ = false
  @State private var autoStarted = false
  private let clock = Timer.publish(every: 0.05, on: .main, in: .common).autoconnect()
  @AppStorage("appearance") private var appearance = 0
  private var accent: Color {
    appearance == 1 ? Color(red: 0, green: 0.39, blue: 0.34) : Color(red: 0.32, green: 0.93, blue: 0.80)
  }
  private var backdrop: Color {
    if appearance == 1 { return Color(.systemGroupedBackground) }
    if appearance == 2 { return Color(red: 0.03, green: 0.047, blue: 0.063) }
    return Color(red: 0.046, green: 0.092, blue: 0.134)
  }
  private let interruption = NotificationCenter.default.publisher(
    for: AVAudioSession.interruptionNotification)

  private var receiverPanel: some View {
    GeometryReader { area in
      ScrollView {
        VStack(spacing: 16) {
          header
          if rx.source >= 3 {
            TextField(rx.source == 3 ? "rtl_tcp host:1234" : "SDR++ host:5259", text: $rx.address)
              .autocorrectionDisabled().textInputAutocapitalization(.never)
              .textFieldStyle(.roundedBorder).disabled(rx.active)
          }
          ViewThatFits {
            HStack {
              tuning
              Spacer()
              stepChoice
            }
            VStack {
              tuning
              stepChoice
            }
          }
          modes
          if !rx.message.isEmpty {
            Text(rx.message).font(.callout).foregroundStyle(.orange)
              .frame(maxWidth: .infinity, alignment: .leading)
          }
          secondaryControls
          stats
          Spectrum(trace: rx.trace, hz: rx.hz, mode: rx.mode, bandwidth: Receiver.widths[rx.mode], step: step, rate: rx.sampleRate, second: rx.second ? rx.secondaryOffset : nil) { hz in
            if rx.tunable { rx.tune(hz) }
          }
          .frame(height: max(260, area.size.height - (area.size.width > 620 ? 320 : 445)))
          ViewThatFits {
            HStack(spacing: 20) {
              gainChoice
              sound
              record
            }
            VStack(spacing: 14) {
              HStack {
                gainChoice
                Spacer()
                record
              }
              sound
            }
          }
          HStack {
            Button("Bookmarks", systemImage: "bookmark") { showBookmarks = true }
              .disabled(!rx.tunable)
            Button("Recordings", systemImage: "folder") { showRecordings = true }
              .disabled(rx.active)
            Button("Instant replay", systemImage: "gobackward") { showReplay = true }
              .popover(isPresented: $showReplay) { replayControls }
          }.buttonStyle(.bordered)
          if let url = rx.recording { Text(url.lastPathComponent).font(.caption.monospaced()) }
        }
        .padding(20)
      }
    }
    .overlay(alignment: .bottom) {
      if rx.replaySave != .idle {
        replayFeedback
          .padding(.horizontal, 20)
          .padding(.bottom, 116)
          .allowsHitTesting(false)
      }
    }
    .background(backdrop.ignoresSafeArea())
    .preferredColorScheme(appearance == 1 ? .light : .dark)
    .tint(accent)
  }

  var body: some View {
    receiverPanel
    .onReceive(clock) { _ in if rx.active { rx.poll() } }
    .onReceive(interruption) { notification in
      if (notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt)
        == AVAudioSession.InterruptionType.began.rawValue
      {
        rx.stop()
      }
    }
    .onChange(of: phase) { _, value in if value == .background { rx.stop() } }
    .onChange(of: rx.mode) { _, m in
      step = m == 1 ? 100000 : 1000
      rx.adjust()
    }
    .onChange(of: rx.second) { rx.adjust() }
    .onChange(of: rx.secondaryMode) { rx.adjust() }
    .onChange(of: rx.secondaryOffset) { rx.adjust() }
    .onChange(of: rx.secondaryVolume) { rx.adjust() }
    .onChange(of: rx.gain) { rx.adjust(gainChanged: true) }
    .onChange(of: rx.volume) { rx.adjust() }
    .onChange(of: rx.muted) { rx.adjust() }
    .onChange(of: rx.source) {
      rx.message = ""
      rx.trace = Trace()
      rx.samples = 0
      rx.station = ""
      if rx.source == 1 {
        rx.tune(99_900_000)
        rx.mode = 1
      }
    }
    .alert("Frequency in MHz", isPresented: $edit) {
      TextField("99.9", text: $input).keyboardType(.decimalPad)
      Button("Tune") {
        if let n = Double(input.replacingOccurrences(of: ",", with: ".")), (24...1766).contains(n) {
          rx.tune(Int((n * 1e6).rounded()))
        } else {
          rx.message = "Enter a frequency from 24 to 1766 MHz."
        }
      }
      Button("Cancel", role: .cancel) {}
    }
    .sheet(isPresented: $showHelp) { help }
    .sheet(isPresented: $showBookmarks) { Bookmarks(rx: rx) }
    .sheet(isPresented: $showRecordings) { Recordings(rx: rx) }
    .onChange(of: history) { configureHistory() }
    .onChange(of: historyIQ) { configureHistory() }
    .onChange(of: rx.state) { _, state in
      if state == 2 { configureHistory() }
      if state == 0 && rx.source == 2 { rx.source = 0 }
    }
    #if targetEnvironment(simulator)
      .onAppear { startSimulatorSession() }
    #endif
  }

  #if targetEnvironment(simulator)
    private func startSimulatorSession() {
      guard !autoStarted else { return }
      autoStarted = true
      let args = ProcessInfo.processInfo.arguments
      if args.contains("--network-pair") {
        rx.source = 4
        rx.address = "127.0.0.1:15259"
        rx.second = true
        rx.start(audio: false)
      } else if args.contains("--replay") {
        rx.source = 2
        rx.muted = true
        rx.start(replay: URL.documentsDirectory.appending(path: "station.wav"))
      } else if args.contains("--usb") {
        rx.start(audio: false)
      }
    }
  #endif

  private var replayControls: some View {
    VStack(alignment: .leading, spacing: 14) {
      Text("Instant replay").font(.headline)
      Picker("Replay length", selection: $history) {
        Text("Off").tag(0)
        ForEach([15, 30, 45, 60], id: \.self) { seconds in
          Text("\(seconds)s").tag(seconds).accessibilityLabel("\(seconds) seconds")
        }
      }.pickerStyle(.segmented)
      Toggle("Keep I/Q", isOn: $historyIQ).disabled(history == 0)
      if history > 0 && rx.state == 2 {
        Divider()
        replayButton(iq: false)
        if historyIQ { replayButton(iq: true) }
      }
    }
    .padding(20)
    .frame(idealWidth: 350)
    .presentationCompactAdaptation(.popover)
  }

  private func replayButton(iq: Bool) -> some View {
    Button {
      showReplay = false
      rx.record(baseband: iq, history: true)
    } label: {
      Label(iq ? "Save recent I/Q" : "Save recent audio", systemImage: "square.and.arrow.down")
        .frame(maxWidth: .infinity, minHeight: 32)
        .contentShape(Rectangle())
    }
    .buttonStyle(.bordered)
    .disabled(rx.replaySave.busy)
  }

  private var replayFeedback: some View {
    let save = rx.replaySave
    return HStack(spacing: 10) {
      switch save {
      case .writing: ProgressView()
      case .saved: Image(systemName: "checkmark.circle.fill").foregroundStyle(accent)
      case .failed: Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange)
      case .idle: EmptyView()
      }
      Text(save.message).font(.callout.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
    }
    .padding(.horizontal, 18)
    .padding(.vertical, 12)
    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16))
    .shadow(color: .black.opacity(0.18), radius: 8, y: 2)
    .task(id: save) {
      guard !save.busy else { return }
      AccessibilityNotification.Announcement(save.message).post()
      try? await Task.sleep(for: .seconds(5))
      if !Task.isCancelled && rx.replaySave == save { rx.replaySave = .idle }
    }
  }

  private func configureHistory() {
    if rx.state == 2 { _ = sdr_history(UInt32(clamping: history), historyIQ) }
  }

  private var header: some View {
    HStack {
      Text("sdr-rs").font(.title2.bold())
      Button {
        showHelp = true
      } label: {
        Image(systemName: "info.circle")
      }
      .accessibilityLabel("USB setup and licenses")
      Spacer()
      Menu {
        Picker("Theme", selection: $appearance) {
          Text("Default").tag(0)
          Text("Dark").tag(2)
          Text("Light").tag(1)
        }
      } label: { Image(systemName: "circle.lefthalf.filled") }
      .accessibilityLabel("Theme")
      Picker("Source", selection: $rx.source) {
        Text("RTL-SDR USB").tag(0)
        Text("Demo").tag(1)
        Text("rtl_tcp").tag(3)
        Text("SDR++ server").tag(4)
        if rx.source == 2 { Text("Replay").tag(2) }
      }
      .disabled(rx.active)
      Button {
        if rx.active { rx.stop() } else { rx.start() }
      } label: {
        Label(rx.active ? "Stop" : "Start", systemImage: rx.active ? "stop.fill" : "play.fill")
          .font(.headline).padding(.horizontal, 8)
      }
      .buttonStyle(.borderedProminent).foregroundStyle(appearance == 1 && !rx.active ? Color.white : Color.black)
      .tint(rx.active ? .orange : accent).disabled(rx.state == 3)
    }
  }

  private var secondaryControls: some View {
    DisclosureGroup("Second channel") {
      Toggle("Mix second channel", isOn: $rx.second)
      if rx.second {
        Text(String(format: "%.6f MHz   %.1f dBFS", Double(rx.hz + rx.secondaryOffset) / 1e6, rx.secondaryLevel))
        Picker("Channel 2 mode", selection: $rx.secondaryMode) {
          ForEach(Receiver.modes.indices, id: \.self) { i in Text(Receiver.modes[i]).tag(i) }
        }.pickerStyle(.segmented)
        Stepper("Offset \(rx.secondaryOffset) Hz", value: $rx.secondaryOffset, in: -650000...150000, step: step)
        Slider(value: Binding(get: { Double(rx.secondaryOffset) }, set: { rx.secondaryOffset = Int($0) }),
               in: -650000...150000, step: 1000)
        HStack { Text("Level"); Slider(value: $rx.secondaryVolume, in: 0...1) }
      }
    }
  }

  private var tuning: some View {
    HStack(spacing: 14) {
      Button {
        rx.tune(rx.hz - step)
      } label: {
        Image(systemName: "minus")
      }
      .accessibilityLabel("Tune down")
      Button {
        input = rx.mhz
        edit = true
      } label: {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
          Text(rx.mhz).font(.system(size: 42, weight: .semibold, design: .rounded))
            .monospacedDigit()
          Text("MHz").font(.headline)
        }.lineLimit(1).minimumScaleFactor(0.5)
      }.buttonStyle(.plain)
      Button {
        rx.tune(rx.hz + step)
      } label: {
        Image(systemName: "plus")
      }
      .accessibilityLabel("Tune up")
    }.buttonStyle(.bordered).disabled(!rx.tunable)
  }

  private var stepChoice: some View {
    Picker("Step", selection: $step) {
      ForEach([100, 1000, 5000, 12500, 25000, 50000, 100000, 200000, 1_000_000], id: \.self) {
        value in
        Text(value == 100 ? "100 Hz" : "\(Double(value)/1000,format:.number) kHz").tag(value)
      }
    }.disabled(!rx.tunable)
  }

  private var modes: some View {
    Picker("Mode", selection: $rx.mode) {
      ForEach(Receiver.modes.indices, id: \.self) { i in Text(Receiver.modes[i]).tag(i) }
    }.pickerStyle(.segmented)
  }

  private var stats: some View {
    HStack {
      Circle().fill(rx.state == 2 && rx.samples > 0 ? accent : .secondary).frame(
        width: 9, height: 9)
      Text(rx.status)
      if !rx.station.isEmpty { Text(rx.station).foregroundStyle(accent).bold() }
      Spacer()
      Text("1.024 MS/s")
      if rx.samples > 0 {
        Text("\(rx.samples) I/Q")
        Text("\(Int(rx.level)) dBFS")
      }
    }.font(.callout.monospacedDigit()).foregroundStyle(.secondary).lineLimit(1).minimumScaleFactor(
      0.6)
  }

  private var gainChoice: some View {
    HStack {
      Text("Gain").foregroundStyle(.secondary)
      Picker("Tuner gain", selection: $rx.gain) {
        Text("Auto").tag(-1)
        ForEach([0, 77, 144, 197, 254, 297, 364, 402, 445, 496], id: \.self) { db in
          Text("\(Double(db)/10,format:.number) dB").tag(db)
        }
      }
    }.disabled(rx.source != 0)
  }

  private var sound: some View {
    HStack {
      Button {
        rx.muted.toggle()
      } label: {
        Image(systemName: rx.muted ? "speaker.slash.fill" : "speaker.wave.2.fill")
      }.accessibilityLabel(rx.muted ? "Unmute" : "Mute")
      Slider(value: $rx.volume, in: 0...1).accessibilityLabel("Volume").disabled(rx.muted)
        .frame(minWidth: 100, maxWidth: 320)
    }
  }

  @ViewBuilder private var record: some View {
    if rx.recording == nil {
      HStack {
        Button("Audio", systemImage: "record.circle") { rx.record(baseband: false) }
        Button("I/Q", systemImage: "record.circle") { rx.record(baseband: true) }
      }.buttonStyle(.bordered).disabled(rx.state != 2)
    } else {
      Button("End recording") { rx.record(baseband: false) }.tint(.red)
    }
  }

  private var help: some View {
    NavigationStack {
      List {
        Section("Direct USB") {
          Link(
            "Get RTLBridge", destination: URL(string: "https://apps.apple.com/app/id6823332375")!)
          Text(
            "Enable the RTLBridge driver in Settings under General, Drivers. Stop its radio and server. Connect the RTL-SDR with the antenna attached, select RTL-SDR USB and tap Start."
          )
          Text(
            "Tap the frequency to enter MHz or tap the spectrum to tune. Recordings are saved in Files under On My iPad, sdr-rs."
          )
        }
        Section("Privacy") {
          Text(
            "Radio processing and recordings stay on your iPad. sdr-rs does not collect personal data or track you."
          )
          Link(
            "Privacy policy",
            destination: URL(
              string: "https://github.com/JuanARoig/sdr-rs/blob/main/ipad/PRIVACY.md")!)
        }
        Section("Licenses") {
          Text(
            "sdr-rs is based on SDR++ by Alexandre Rouma and contributors. The RTLBridge interface is copyright 2026 Arved Viehweger."
          )
          Link("Source code", destination: URL(string: "https://github.com/JuanARoig/sdr-rs")!)
          ForEach(["LICENSE", "Apache-2.0.txt", "NOTICE.txt", "Dependencies.txt"], id: \.self) {
            name in
            NavigationLink(name) {
              if let url = Bundle.main.url(forResource: name, withExtension: nil),
                let text = try? String(contentsOf: url, encoding: .utf8)
              {
                ScrollView { Text(text).font(.footnote).padding() }
              }
            }
          }
        }
      }
      .navigationTitle("sdr-rs")
      .toolbar { Button("Done") { showHelp = false } }
    }
  }
}
