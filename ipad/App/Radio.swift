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
  @Published private var primaryWidths = Receiver.widths
  @Published private var secondWidths = Receiver.widths
  var bandwidth: Int {
    decoder == 0 && !scanning && !groupEnabled ? primaryWidths[mode] : Self.widths[mode]
  }
  var secondaryBandwidth: Int { secondWidths[secondaryMode] }
  var canResize: Bool {
    !locked && !reconnecting && !scanning && decoder == 0 && !groupEnabled && (state == 0 || state == 2)
  }

  func recallWidth(_ value: Int?) {
    primaryWidths[mode] = value ?? Self.widths[mode]
  }

  func setWidth(_ value: Int, secondChannel: Bool = false) {
    guard canResize, ChannelWidth.range(secondChannel ? secondaryMode : mode).contains(value) else { return }
    let old = secondChannel ? secondaryBandwidth : bandwidth
    guard value != old else { return }
    if secondChannel { secondWidths[secondaryMode] = value } else { primaryWidths[mode] = value }
    if active && !sdr_adjust(dial, false) {
      if secondChannel { secondWidths[secondaryMode] = old } else { primaryWidths[mode] = old }
    }
  }

  @Published var mode = 1
  @Published var source = 0
  @Published var address = ""
  @Published var second = false
  @Published var secondaryMode = 0
  @Published var secondaryOffset = -245000
  @Published var secondaryVolume = 0.2
  @Published var secondaryLevel: Float = -140
  @Published var sampleRate = 1_024_000
  @Published var locked = false
  @Published var automatic = false
  @Published var hysteresis = false
  @Published var soft = false
  static let decoders = ["Off", "ADS-B (1090 MHz)", "Weather alerts (SAME)", "AIS", "APRS", "SSTV (Robot 36 FM)", "Dual AIS", "UAT (978 MHz)", "ACARS", "SSTV (Martin M1 FM)", "SSTV (Martin M2 FM)", "VOR"]
  @Published var decoder: UInt8 = 0
  @Published var dcs: Int16 = 0
  @Published var synchronousAM = false
  @Published var notch = false
  @Published var afc = false
  @Published var autoReduction = true
  @Published var reduction = 0.0
  @Published var decoded = ""
  @Published var plot: CGImage?
  @Published var peakSnap = false
  @Published var previous: Int?
  @Published var clipEnd = 0
  @Published var clipLength = 0
  @Published var held = false
  @Published var weather = false
  @Published var activity: [Preset] = []
  @Published var temporary = Set<Int>()
  @Published var excluded = Set(UserDefaults.standard.array(forKey: "scanExcluded") as? [Int] ?? [])
  func sendLockouts() {
    let items = excluded.union(temporary).prefix(4096).map { UInt32(clamping: $0) }
    if scanning { _ = sdr_exclude(items, UInt32(items.count)) }
    UserDefaults.standard.set(Array(excluded), forKey: "scanExcluded")
  }
  func snap(_ hz: Int) -> Int {
    guard active, peakSnap, samples > 0 else { return hz }
    return center + Int(sdr_peak(&data, Int32(clamping: hz - center)))
  }
  func readSignals() {
    if data.decoded.0 != 0 {
      decoded = withUnsafeBytes(of: &data.decoded) {
        String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self)
      }
      if data.image_size == 0 { plot = nil }
    }
    guard data.image_size > 0 && data.image_size <= 320 * 256 * 3 else { return }
    let w = Int(data.image_width), h = Int(data.image_height)
    let n = Int(data.image_size), color = n == w*h*3
    var bytes = [UInt8](repeating: 0, count: n)
    guard sdr_image(&bytes, data.image_size),
      let provider = CGDataProvider(data: Data(bytes) as CFData) else { return }
    plot = CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: color ? 24 : 8,
      bytesPerRow: n / h, space: color ? CGColorSpaceCreateDeviceRGB() : CGColorSpaceCreateDeviceGray(),
      bitmapInfo: [], provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
  }
  @Published var retryUSB = false
  @Published var retry = USBRecovery()
  @Published var hadScan = false
  @Published var scanning = false { didSet { if scanning { hadScan = true } } }
  @Published var delay: UInt32 = 0
  @Published var paused = false
  @Published var preview: UInt32 = 0
  @Published var splitMiB: UInt32 = 0
  @Published var center = 99_655_000
  @Published var diagnostic = ""
  var reconnecting: Bool { retry.time != nil }
  var tunable: Bool {
    !(groupEnabled && active) && RadioLibrary.canTune(source: source, locked: locked, scanning: scanning, reconnecting: reconnecting)
  }
  @Published var hz = 99_900_000
  @Published var volume = 0.45
  @Published var muted = false
  @Published var gain = -1
  @Published var gainLimit = -1
  @Published var suggested = -1
  @Published var adaptiveBuffer = false
  @Published var priority = false
  var callClock: UInt64 = 0
  @Published var groupEnabled = false
  @Published var groupText = ""
  @Published var groupGate = -55.0
  @Published var airVoice = false
  @Published var groupActivity = ""
  var callFrequencies: [UInt64] = []
  func callLabel(_ age: UInt64) -> String {
    let time = String(format: "%.1f s ago", Double(age)/1000)
    guard let i = calls.firstIndex(of: UInt32(clamping: age)), callFrequencies.indices.contains(i),
          callFrequencies[i] > 0 else { return time }
    return String(format: "%.6f MHz  ", Double(callFrequencies[i])/1e6) + time
  }
  @Published var calls: [UInt32] = []
  @Published var historyPoints: [SignalPoint] = []
  var historyVisible = false
  private var trendSecond: UInt64?
  @Published var usbRate = 1_024_000
  @Published var ppm = 0
  @Published var direct = 0
  @Published var adjacent = false
  @Published var multipath = false
  @Published var digitalAGC = false
  @Published var profileMessage = ""

  // Explicit recall avoids applying a previous dongle's settings on hot plug.
  func profile(save: Bool) {
    guard !active, !reconnecting, source == 0 else { return }
    let id = sdr_device()
    guard id != 0 else { profileMessage = "Connect a receiver with a serial number and enable the sdr-rs driver."; return }
    let key = "usb.\(id)"
    if save {
      UserDefaults.standard.set([gain, usbRate, ppm], forKey: key)
      profileMessage = "Saved gain, rate and correction for this receiver."
    } else if let values = UserDefaults.standard.array(forKey: key) as? [Int],
              values.count == 3, (-1...496).contains(values[0]),
              [1_024_000, 2_000_000, 2_048_000, 2_400_000].contains(values[1]), (-200...200).contains(values[2]) {
      gain = values[0]; usbRate = values[1]; ppm = values[2]
      profileMessage = "Restored receiver settings."
    } else { profileMessage = "No saved settings for this receiver." }
  }
  @Published var state: UInt32 = 0
  @Published var level: Float = -140
  @Published var samples: UInt64 = 0
  @Published var issue = ""
  @Published var station = ""
  var timestamps = false
  func canReplay(_ stamp: UInt64) -> Bool {
    guard state == 2, sampleRate > 0 else { return false }
    let now = samples * 1000 / UInt64(sampleRate)
    return now >= stamp && now - stamp < data.audio_ms
  }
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
    Dial(hz: UInt32(hz), mode: UInt32(mode), replay_center: UInt32(center), volume: muted ? 0 : Float(volume), gain: Int32(gain),
         relative: Int32(secondaryOffset), secondary_mode: second ? UInt32(secondaryMode) : UInt32.max,
         secondary_level: muted ? 0 : Float(secondaryVolume),
         bandwidth: UInt32(bandwidth), secondary_bandwidth: UInt32(secondaryBandwidth),
         automatic: automatic, hysteresis: hysteresis, soft: soft, decoder: decoder, dcs: dcs,
         sync_am: synchronousAM, notch: notch, afc: afc, reduction: UInt8(reduction),
         auto_nr: autoReduction, usb_rate: UInt32(usbRate), direct: UInt32(direct),
         ppm: Int32(ppm), digital_agc: digitalAGC, adjacent: adjacent, multipath: multipath, adaptive_buffer: adaptiveBuffer, priority: priority)
  }
  var status: String {
    if state == 1 { return "Opening" }
    if state == 3 { return "Stopping" }
    if state == 0 { return "Idle" }
    if samples == 0 { return "Waiting for samples" }
    if source >= 3 { return "Network" }
    return source == 0 ? "USB live" : (source == 1 ? "Demo" : "Replay")
  }

  func start(replay: URL? = nil, replayCenter: Int? = nil, marker: UInt32 = 0, audio: Bool = true, retrying: Bool = false) {
    if !retrying { retry.cancel() }
    if source == 0 && direct != 0 && !(500_000...28_800_000).contains(hz) {
      message = "Tune between 0.5 and 28.8 MHz or turn off direct sampling."
      return
    }
    guard !active else { return }
    groupActivity = ""
    let group = groupEnabled && replay == nil
    let input = group ? groupText : ""
    let middle = input.withCString { sdr_group($0, Float(groupGate), airVoice) }
    if group {
      guard !second, decoder == 0, direct == 0, middle > 0 else {
        message = "Enter up to six group channels. Turn off second channel, decoder and direct sampling."
        return
      }
      hz = Int(middle)
    }
    data = Readout()
    gainLimit = -1
    calls = []; historyPoints = []; trendSecond = nil; suggested = -1
    decoded = ""; plot = nil; hadScan = false; held = false; weather = false
    center = group ? hz : replayCenter ?? Int(sdr_capture_center(UInt32(hz), source == 0 && direct != 0))
    delay = 0
    paused = false
    preview = 0
    scanning = false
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
      ok = url.path.withCString { sdr_begin_at(2, dial, audio, $0, marker) }
    } else {
      if source >= 3 {
        ok = address.withCString { sdr_begin(UInt32(source), dial, audio, $0) }
      } else { ok = sdr_begin(UInt32(source), dial, audio, nil) }
    }
    if ok { state = 1 }
    poll()
    if !ok {
      deactivate()
      if replay != nil { source = 0 }
    }
  }

  func tick(foreground: Bool) {
    if active { poll() }
    if !retryUSB || source != 0 { if reconnecting { retry.cancel() }; return }
    if !active && foreground && reconnecting && retry.due(Date()) { start(retrying: true) }
  }

  func stop() {
    if reconnecting { message = "" }
    retry.cancel()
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

  func tune(_ newHz: Int, origin: Int? = nil) {
    guard !locked, !(groupEnabled && active) else { return }
    let hf = source == 0 && direct != 0
    guard (hf ? 500_000...28_800_000 : 24_000_000...1_766_000_000).contains(newHz) else {
      message = hf ? "Tune between 0.5 and 28.8 MHz." : "Tune between 24 and 1766 MHz."
      return
    }
    guard hz != newHz else { return }
    previous = origin ?? hz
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
      if sdr_record(nil, false, splitMiB) { recording = nil }
      return
    }
    let kind = baseband ? "IQ" : "Audio"
    let frequency = baseband ? center : hz
    let suffix = baseband ? "_\(hz)" : ""
    let filename = "\(kind)_\(frequency)_\(Self.modes[mode])_\(Int(Date().timeIntervalSince1970 * 1000))\(suffix).wav"
    let url = URL.documentsDirectory.appending(path: filename)
    if history {
      guard !replaySave.busy else { return }
      replaySave = .writing(iq: baseband)
      if !url.path.withCString({ sdr_save_history($0, baseband, UInt32(clipEnd), UInt32(clipLength)) }) {
        replaySave = .failed("Check that the receiver is running.")
      }
      return
    }
    if url.path.withCString({ sdr_record($0, baseband, splitMiB) }) { recording = url }
  }

  func seek(_ ms: UInt32, pause: Bool = false, frequency: Int = 0) {
    guard state == 2 else { return }
    if frequency != 0 && (ms > data.available || ms < 25) {
      message = "Select a signal inside the available I/Q history."
      return
    }
    _ = sdr_shift(ms, pause, UInt32(clamping: frequency))
  }

  func endScan() {
    _ = sdr_scan(0, 0, 0, 0, false)
    scanning = false
    adjust()
  }

  func poll() {
    let wasActive = active
    let changed = sdr_poll(&data)
    if decoder != 0 { readSignals() }
    if scanning && data.scan_hz > 0 {
      if hz != Int(data.scan_hz) { hz = Int(data.scan_hz) }
      if mode != Int(data.scan_mode) { mode = Int(data.scan_mode) }
      if data.hit && activity.first?.hz != hz {
        let service = withUnsafeBytes(of: &data.station) {
          String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self)
        }
        activity.insert(Preset(name: service, hz: hz, mode: mode), at: 0)
        if activity.count > 200 { activity.removeLast() }
      }
    }
    if scanning && !data.scanning { scanning = false; held = false; weather = false }
    if state != data.state { state = data.state }
    if replaySave.busy && (data.replay_result != 0 || state == 0) {
      let error = withUnsafeBytes(of: &data.replay_error) {
        String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self)
      }
      replaySave = replaySave.update(result: data.replay_result, error: error, stopped: state == 0)
    }
    if data.rate > 0 && sampleRate != Int(data.rate) { sampleRate = Int(data.rate) }
    if changed {
      if samples == 0 && data.samples > 0 && retry.attempts > 0 { retry.cancel() }
      if data.center > 0 && Int(data.center) != center {
        center = Int(data.center)
        trace = Trace()
      }
      if delay != data.delay { delay = data.delay }
      if paused != data.paused { paused = data.paused }
      if preview != data.preview { preview = data.preview }
      let stats = "Near full scale \(data.clipped)   Slow reads \(data.stalls)   Lost I/Q \(data.lost)\nMissing audio \(data.missing)   Dropped \(data.dropped)"
      let completed = withUnsafeBytes(of: &data.calls) { Array($0.bindMemory(to: UInt32.self).prefix(while: { $0 > 0 })) }
      callClock = data.call_clock
      if !completed.isEmpty { callFrequencies = withUnsafeBytes(of: &data.call_hz) { Array($0.bindMemory(to: UInt64.self).prefix(completed.count)) } }
      if groupEnabled {
        let status = withUnsafeBytes(of: &data.activity) { String(decoding: $0.prefix(while: { $0 != 0 }), as: UTF8.self) }
        if status != groupActivity { groupActivity = status }
      }
      if !calls.isEmpty || !completed.isEmpty { calls = completed }
      if historyVisible && trendSecond != data.samples / UInt64(max(sampleRate, 1)) {
        trendSecond = data.samples / UInt64(max(sampleRate, 1))
        var points = [SignalPoint](repeating: SignalPoint(), count: 60)
        let count = sdr_trend(&points, 60)
        historyPoints = Array(points.prefix(Int(count)))
      }
      if suggested != Int(data.suggested) { suggested = Int(data.suggested) }
      if gainLimit != Int(data.gain_limit) { gainLimit = Int(data.gain_limit) }
      if stats != diagnostic { diagnostic = stats }
      secondaryLevel = data.second_level
      let row = withUnsafeBytes(of: &data.bins) { Array($0.bindMemory(to: Float.self)) }
      trace.push(row, samples: data.samples, timestamps: timestamps)
      let warning = withUnsafeBytes(of: &data.issue) {
        String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self)
      }
      if issue != warning { issue = warning }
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
    if wasActive && !active {
      let restore = state == 0 && data.retryable && source == 0 && retryUSB
      retry.failed(now: Date(), received: samples > 0, enabled: restore)
      if reconnecting { message = "USB disconnected. Reconnecting (\(retry.attempts)/8)." }
      scanning = false
      deactivate()
    }
  }
}

private struct WidthControl: View {
  let mode: Int
  let width: Int
  let apply: (Int) -> Void
  @State private var presented = false
  @State private var typed = ""
  @State private var preview: Int?
  @FocusState private var entering: Bool
  private var limits: ClosedRange<Int> { ChannelWidth.range(mode) }

  private var valid: Int? {
    guard let v = Int(typed), limits.contains(v) else { return nil }
    return v
  }

  private func commit(_ value: Int) {
    entering = false
    let bounded = min(limits.upperBound, max(limits.lowerBound, value))
    apply(bounded)
    typed = String(bounded)
    preview = nil
  }

  // Use the finger position even on a fast drag. Only the release changes the DSP filter.
  private var slider: some View {
    GeometryReader { frame in
      let length = max(1, frame.size.width - 30)
      let fraction = Double((preview ?? width) - limits.lowerBound) / Double(limits.upperBound - limits.lowerBound)
      ZStack(alignment: .leading) {
        Capsule().fill(.secondary.opacity(0.3)).frame(height: 6)
        Capsule().fill(.tint).frame(width: length * fraction + 15, height: 6)
        Circle().fill(.white).frame(width: 30, height: 30).shadow(color: .black.opacity(0.3), radius: 2)
          .offset(x: length * fraction)
      }
      .frame(height: 44)
      .contentShape(Rectangle())
      .gesture(DragGesture(minimumDistance: 0)
        .onChanged { value in
          let hz = ChannelWidth.slider(mode, fraction: (value.location.x - 15) / length)
          preview = hz
          typed = String(hz)
        }
        .onEnded { value in
          commit(ChannelWidth.slider(mode, fraction: (value.location.x - 15) / length))
        })
    }
    .frame(height: 44)
    .accessibilityRepresentation {
      Slider(value: Binding(get: { Double(width) }, set: { commit(Int($0.rounded())) }),
             in: Double(limits.lowerBound)...Double(limits.upperBound))
      .accessibilityLabel("Filter bandwidth")
      .accessibilityValue(ChannelWidth.label(preview ?? width))
    }
  }

  var body: some View {
    Button("Bandwidth \(ChannelWidth.label(width))") {
      typed = String(width)
      preview = nil
      presented = true
    }
    .monospacedDigit().fixedSize().frame(minHeight: 44).contentShape(Rectangle())
    .popover(isPresented: $presented) {
      VStack(alignment: .leading, spacing: 14) {
        HStack {
          Text("\(Receiver.modes[mode]) bandwidth").font(.headline)
          Spacer()
          Button("Done") {
            if let value = valid { commit(value); presented = false }
          }.buttonStyle(.borderedProminent).disabled(valid == nil)
        }
        HStack {
          TextField("Bandwidth in Hz", text: $typed).textFieldStyle(.roundedBorder)
            .keyboardType(.numbersAndPunctuation).monospacedDigit()
            .focused($entering).submitLabel(.done)
            .onSubmit { if let value = valid { commit(value) } }
          Text("Hz")
        }
        if valid == nil {
          Text("Enter \(limits.lowerBound) to \(limits.upperBound) Hz").font(.caption)
        }
        slider
        HStack {
          Stepper(ChannelWidth.label(preview ?? width), onIncrement: { commit(width + ChannelWidth.step(mode)) },
                  onDecrement: { commit(width - ChannelWidth.step(mode)) })
        }
        Button("Reset to \(ChannelWidth.label(Receiver.widths[mode]))") { commit(Receiver.widths[mode]) }
      }
      .padding().frame(width: 320)
      .presentationCompactAdaptation(.popover)
      .onChange(of: width) { typed = String(width) }
    }
  }
}

struct ReceiverView: View {
  @StateObject private var rx = Receiver()
  @Environment(\.scenePhase) private var phase
  @State private var edit = false
  @State private var input = ""
  @State private var step = 100000
  @State private var graphWidth: Int?
  @State private var showHelp = false
  @State private var showTraffic = false
  @State private var showBand = false
  @State private var tracking = TrafficOptions()
  @State private var groupName = ""
  @AppStorage("channelGroups") private var groupList = Data()
  private var channelGroups: [String:String] { (try? JSONDecoder().decode([String:String].self, from: groupList)) ?? [:] }
  private var groupPanel: some View {
    DisclosureGroup("Airband and channel groups") {
      Toggle("AM speech filter and longer squelch hold", isOn: $rx.airVoice)
      Toggle("Monitor group instead of first channel", isOn: $rx.groupEnabled)
      if rx.groupEnabled {
        Text("One frequency per line, up to six within the same capture. Use MHz and AM, CH, NFM or WFM. CH accepts 8.33 and 25 kHz aviation designators. AM interrupts FM.").font(.caption)
        Text("118.100 AM Tower\n118.350 AM Ground").font(.caption.monospaced())
        TextEditor(text: $rx.groupText).frame(minHeight: 96).autocorrectionDisabled()
          .overlay(RoundedRectangle(cornerRadius: 5).stroke(.secondary)).accessibilityLabel("Group frequencies")
        TextField("Airport or group", text: $groupName)
        HStack {
          Menu("Load") {
            ForEach(channelGroups.keys.sorted(), id: \.self) { key in
              Button(key) { groupName = key; rx.groupText = channelGroups[key] ?? "" }
            }
          }.disabled(channelGroups.isEmpty)
          Button("Save") {
            var list = channelGroups
            list[groupName] = rx.groupText
            if let encoded = try? JSONEncoder().encode(list) { groupList = encoded }
          }.disabled(groupName.isEmpty || groupName.count > 48 || rx.groupText.isEmpty || rx.groupText.utf8.count > 2048 || (channelGroups.count >= 64 && channelGroups[groupName] == nil))
          Button("Remove") {
            var list = channelGroups
            list.removeValue(forKey: groupName)
            if let encoded = try? JSONEncoder().encode(list) { groupList = encoded }
          }.disabled(channelGroups[groupName] == nil)
        }.buttonStyle(.bordered)
        if !rx.automatic {
          LabeledContent("Group gate", value: "\(Int(rx.groupGate)) dBFS")
          Slider(value: $rx.groupGate, in: -119...0, step: 1)
        }
      }
    }.disabled(rx.active)
  }
  @AppStorage("plan") private var plan = 7
  @AppStorage("timestamps") private var timestamps = false
  @AppStorage("measure") private var measure = false
  @State private var showBookmarks = false
  @State private var showRecordings = false
  @State private var showReplay = false
  @State private var showScan = false
  @State private var showReceiver = false
  @State private var rewindWaterfall = false
  @State private var tuneIQ = false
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

  @ViewBuilder private var frequencyControls: some View {
    if rx.source >= 3 {
      TextField(rx.source == 3 ? "rtl_tcp host:1234" : "SDR++ host:5259", text: $rx.address)
        .autocorrectionDisabled().textInputAutocapitalization(.never)
        .textFieldStyle(.roundedBorder).disabled(rx.active)
    }
    ViewThatFits {
      HStack { tuning; Spacer(); widthChoice; stepChoice }
      VStack { tuning; HStack { widthChoice; Spacer(); stepChoice } }
    }
    modes.disabled(rx.scanning)
    if let previous = rx.previous {
      Button("Previous " + String(format: "%.6f MHz", Double(previous)/1e6)) { rx.tune(previous) }
        .disabled(!rx.tunable)
    }
  }

  private var spectrum: some View {
    Spectrum(trace: rx.trace, hz: rx.hz, mode: rx.mode, bandwidth: rx.bandwidth,
      resize: rx.canResize ? { rx.setWidth($0) } : nil, draft: $graphWidth,
      step: step, rate: rx.sampleRate, second: rx.second ? rx.secondaryOffset : nil,
      capture: rx.active ? rx.center : Int(sdr_capture_center(UInt32(rx.hz), rx.source == 0 && rx.direct != 0)),
      calls: rewindWaterfall && history > 0 && rx.state == 2 ? rx.calls : [],
      replay: rewindWaterfall && history > 0 && rx.state == 2 ? listenAgain : nil
    ) { hz, origin, onSpectrum in
      if rx.tunable { rx.tune(onSpectrum ? rx.snap(hz) : hz, origin: origin) }
    }
  }

  private func listenAgain(row: Int, hz: Int) {
    guard let ms = RadioLibrary.delay(row: row, times: rx.trace.times, rate: rx.sampleRate, seconds: history)
    else { rx.message = "That row is outside the replay buffer."; return }
    if !(historyIQ && tuneIQ), let start = rx.calls.min(by: { abs(Int($0)-Int(ms)) < abs(Int($1)-Int(ms)) }),
       abs(Int(ms)-Int(start)) <= 200 { rx.seek(start); return }
    rx.seek(ms, frequency: historyIQ && tuneIQ ? hz : 0)
  }

  private var quickReplay: some View {
    HStack {
      Button(rx.paused ? "Resume" : "Pause") { rx.seek(rx.delay, pause: !rx.paused) }
      Button("-5 s") { rx.seek(rx.delay + 5000) }
      Button("Live") { rx.seek(0) }
      if rx.delay > 0 { Text(String(format: "-%.1f s", Double(rx.delay)/1000)).monospacedDigit() }
      if rx.preview > 0 { Text(String(format: "I/Q %.3f MHz", Double(rx.preview)/1e6)) }
    }.font(.callout).buttonStyle(.bordered)
  }

  private var shortcuts: some View {
    HStack {
      Button("Bookmarks", systemImage: "bookmark") { showBookmarks = true }.disabled(!rx.tunable)
      Button("Recordings", systemImage: "folder") { showRecordings = true }.disabled(rx.active || rx.reconnecting)
      Button("Instant replay", systemImage: "gobackward") { showReplay = true }
        .popover(isPresented: $showReplay) { replayControls }
      if rx.scanning {
        if !rx.weather {
          Menu(rx.held ? "Held" : "Scan options") {
            Button(rx.held ? "Resume" : "Hold") { rx.held.toggle(); _ = sdr_hold(rx.held) }
            Button("Next") { _ = sdr_scan(0,0,1,0,false) }
            Button("Exclude this session") { rx.temporary.insert(rx.hz); rx.sendLockouts() }
            Button("Always exclude") { rx.excluded.insert(rx.hz); rx.sendLockouts() }
          }
        }
        Button("Stop scan", systemImage: "stop.circle") { rx.endScan() }
      } else {
        Button("Scan", systemImage: "dot.radiowaves.right") { showScan = true }
          .disabled(!rx.tunable || rx.state != 2 || rx.second || rx.recording != nil || rx.decoder == 1 || rx.decoder == 6 || rx.decoder == 7)
          .popover(isPresented: $showScan) { ScanPanel(rx: rx) }
      }
    }.buttonStyle(.bordered)
  }

  private var footer: some View {
    VStack(spacing: 6) {
      if history > 0 && rx.state == 2 { quickReplay }
      ViewThatFits {
        HStack { sound; record.disabled(rx.scanning); shortcuts }
        VStack { HStack { sound; record.disabled(rx.scanning) }; shortcuts }
        VStack { sound; record.disabled(rx.scanning); shortcuts.labelStyle(.iconOnly) }
      }
    }.padding(.horizontal).background(.bar)
  }

  @State private var remainingSpace: Int?
  private var hardware: some View {
    DisclosureGroup("USB receiver") {
      VStack(alignment: .leading, spacing: 12) {
        Button("Open driver settings") {
          if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
        }
        Text("Enable sdr-rs under Drivers. Use only one RTL-SDR driver at a time.").font(.caption)
        Group {
          LabeledContent("Sample rate") {
            if rx.decoder == 7 { Text("2.4 MS/s (UAT)") }
            else if rx.decoder == 1 {
              Picker("ADS-B rate", selection: Binding(get: { rx.usbRate == 2_400_000 ? 2_400_000 : 2_000_000 }, set: { rx.usbRate = $0 })) {
                Text("2 MS/s").tag(2_000_000)
                Text("2.4 MS/s").tag(2_400_000)
              }.labelsHidden()
            }
            else {
              Picker("Sample rate", selection: $rx.usbRate) {
                Text("1.024 MS/s").tag(1_024_000)
                Text("2 MS/s").tag(2_000_000)
                Text("2.048 MS/s").tag(2_048_000)
                Text("2.4 MS/s").tag(2_400_000)
              }.labelsHidden()
            }
          }
          Stepper("Correction \(rx.ppm) ppm", value: $rx.ppm, in: -200...200)
          Toggle("RTL digital AGC", isOn: $rx.digitalAGC)
          Toggle("Adaptive playback buffer", isOn: $rx.adaptiveBuffer)
          LabeledContent("Direct sampling") {
            Picker("Direct sampling", selection: $rx.direct) {
              Text("Off").tag(0); Text("I").tag(1); Text("Q").tag(2)
            }.labelsHidden()
          }.disabled(rx.decoder != 0)
          if rx.direct != 0 { Text("Set 0.5 to 28.8 MHz. Requires a compatible input.").font(.caption) }
          HStack { Button("Save profile") { rx.profile(save: true) }
            Spacer()
            Button("Load profile") { rx.profile(save: false) } }
          if !rx.profileMessage.isEmpty { Text(rx.profileMessage).font(.caption) }
        }.disabled(rx.active || rx.reconnecting)
      }.padding(.top, 8)
    }
  }

  private var receiverOptions: some View {
    ScrollView {
    VStack(alignment: .leading, spacing: 16) {
      Text("Receiver").font(.headline)
      if rx.source == 0 { hardware }
      LabeledContent("Decoder") {
        Picker("Decoder", selection: $rx.decoder) {
          ForEach(Array(Receiver.decoders.enumerated()), id: \.offset) { i, name in
            Text(name).tag(UInt8(i))
          }
        }.labelsHidden().pickerStyle(.menu)
      }.disabled(rx.active || rx.locked || rx.reconnecting)
      .onChange(of: rx.decoder) { _, id in
        rx.decoded = ""; rx.plot = nil
        if id != 0 { rx.groupEnabled = false; rx.direct = 0; rx.mode = 0 }
        if id == 1 { rx.tune(1_090_000_000) }
        if id == 7 { rx.tune(978_000_000) }
        if id == 8 || id == 11 { rx.mode = 2 }
        if id == 3 || id == 6 { rx.tune(161_975_000) }
      }
      if rx.decoder == 2 { Text("Experimental. Do not rely on this for warnings.").font(.caption) }
      if rx.mode == 0 {
        LabeledContent("DCS") {
          Picker("DCS", selection: $rx.dcs) {
            Text("Off").tag(Int16(0))
            Text("Monitor").tag(Int16(512))
            ForEach(TrafficOptions.codes, id: \.self) { code in
              Text(String(format: "%03oN", Int(code))).tag(code)
              Text(String(format: "%03oI", Int(code))).tag(-code)
            }
          }.labelsHidden().pickerStyle(.menu)
        }.disabled(rx.scanning)
      }
      if rx.mode != 7 && rx.decoder == 0 {
        groupPanel
        DisclosureGroup("Signal processing") {
          Toggle("Reject adjacent carrier (experimental)", isOn: $rx.adjacent).onChange(of: rx.adjacent) { rx.adjust() }
          if rx.mode == 1 {
            Toggle("FM multipath correction (experimental)", isOn: $rx.multipath).onChange(of: rx.multipath) { rx.adjust() }
          }
          if rx.mode == 2 { Toggle("Synchronous AM", isOn: $rx.synchronousAM) }
          if rx.mode <= 2 { Toggle("Automatic frequency correction", isOn: $rx.afc) }
          if rx.mode == 0 || (2...5).contains(rx.mode) {
            Toggle("Automatic notch", isOn: $rx.notch)
          }
          Toggle("Automatic noise reduction", isOn: $rx.autoReduction)
          if !rx.autoReduction {
            LabeledContent("Noise reduction", value: "\(Int(rx.reduction))%")
            Slider(value: $rx.reduction, in: 0...100, step: 5)
          }
        }.disabled(rx.scanning)
      }
      Toggle("Snap to peak", isOn: $rx.peakSnap)
      Toggle("Squelch hysteresis (3 dB)", isOn: $rx.hysteresis).disabled(rx.scanning)
      Toggle("Fade squelch (5 ms)", isOn: $rx.soft).disabled(rx.scanning)
      Toggle("Automatic squelch", isOn: $rx.automatic).disabled(rx.scanning)
      if rx.source == 0 { Toggle("Reconnect USB", isOn: $rx.retryUSB) }
      LabeledContent("Split WAV") {
        Picker("Split WAV", selection: $rx.splitMiB) {
          Text("Off").tag(UInt32(0))
          ForEach([64, 256, 1024, 2048], id: \.self) { size in Text("\(size) MiB").tag(UInt32(size)) }
        }.labelsHidden().pickerStyle(.menu)
      }.disabled(rx.recording != nil)
      if let bytes = remainingSpace {
        Text(String(format: "%.2f GiB free", Double(bytes)/1073741824))
        Text("Audio \(bytes / 192000 / 60) min   I/Q \(bytes / max(1, rx.sampleRate) / 8 / 60) min")
      }
      if rx.active {
        if rx.source == 0 && rx.direct == 0 && rx.suggested >= 0 {
          Text(String(format: "Suggested manual gain %.1f dB", Double(rx.suggested)/10)).font(.caption)
        }
        DisclosureGroup("Signal history") {
          SignalHistory(points: rx.historyPoints)
            .onAppear { rx.historyVisible = true }
            .onDisappear { rx.historyVisible = false }
        }
        Text(rx.diagnostic).font(.caption.monospacedDigit())
      }
      DisclosureGroup("Spectrum") {
        LabeledContent("Band plan") {
          Picker("Band plan", selection: $plan) {
            Text("Off").tag(-1)
            ForEach(TrafficOptions.plans.indices, id: \.self) { i in
              Text(TrafficOptions.plans[i]).tag(i)
            }
          }.labelsHidden().pickerStyle(.menu)
        }
        Toggle("Measure two points", isOn: $measure)
        Toggle("Waterfall time (UTC)", isOn: $timestamps)
      }
      DisclosureGroup("Compare antennas") {
        TimelineView(.periodic(from: .now, by: 1)) { _ in
          let result: String = tracking.read(10, -1) ?? ""
          Text(result).font(.caption.monospacedDigit())
        }
        HStack {
          ForEach(["A", "B"], id: \.self) { slot in
            Button("Measure " + slot) { _ = tracking.data(10, slot == "A" ? 0 : 1) }.disabled(rx.state != 2)
          }
          Button("Cancel") { _ = tracking.data(10, 2) }
        }
        Text("Use the same frequency and gain for both 30-second measurements.").font(.caption)
      }
    }.padding()
    }.frame(idealWidth: 360, idealHeight: 600)
    .task {
      repeat {
        remainingSpace = try? URL.documentsDirectory.resourceValues(forKeys: [.volumeAvailableCapacityKey]).volumeAvailableCapacity
        try? await Task.sleep(for: .seconds(5))
      } while !Task.isCancelled
    }
  }

  private var receiverPanel: some View {
    GeometryReader { area in
      VStack(spacing: 10) {
        header.padding(.horizontal)
        ScrollView {
          VStack(spacing: 12) {
            frequencyControls
            if !rx.message.isEmpty {
              Text(rx.message).font(.callout).foregroundStyle(.orange)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            if [1, 2, 3, 4, 6, 7, 8].contains(rx.decoder) {
              Button(rx.decoder == 2 ? "SAME areas and reports" : rx.decoder == 8 ? "ACARS reports" : "Map, targets and reports",
                     systemImage: rx.decoder == 2 ? "cloud.rain" : rx.decoder == 8 ? "list.bullet" : "map") { showTraffic = true }
            }
            if rx.hadScan {
              Button("Scan occupancy", systemImage: "chart.bar") { showBand = true }
            }
            if let plot = rx.plot {
              Image(decorative: plot, scale: 1).resizable().scaledToFit().frame(height: 240)
            }
            if !rx.decoded.isEmpty { Text(rx.decoded).font(.callout.monospacedDigit()).textSelection(.enabled) }
            if rx.active && !rx.groupActivity.isEmpty { Text(rx.groupActivity).font(.caption.monospacedDigit()) }
            secondaryControls.disabled(rx.scanning || rx.groupEnabled)
            stats
            spectrum.frame(height: max(230, area.size.height - (area.size.width > 620 ? 356 : 460)))
            gainChoice.disabled(rx.scanning)
            if let url = rx.recording { Text(url.lastPathComponent).font(.caption.monospaced()) }
          }.padding(.horizontal)
        }
        footer
      }.padding(.vertical, 8)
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

  private var livePanel: some View {
    receiverPanel
      .onReceive(clock) { _ in rx.tick(foreground: phase == .active) }
      .onReceive(interruption) { notification in
        if (notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt)
          == AVAudioSession.InterruptionType.began.rawValue
        {
          rx.stop()
        }
      }
      .onChange(of: phase) { _, value in if value == .background { rx.stop() } }
  }

  private var signalProcessingPanel: some View {
    livePanel
      .onChange(of: rx.automatic) { rx.adjust() }
      .onChange(of: rx.hysteresis) { rx.adjust() }
      .onChange(of: rx.synchronousAM) { rx.adjust() }
      .onChange(of: rx.notch) { rx.adjust() }
      .onChange(of: rx.afc) { rx.adjust() }
      .onChange(of: rx.autoReduction) { rx.adjust() }
      .onChange(of: rx.reduction) { rx.adjust() }
  }

  private var channelPanel: some View {
    signalProcessingPanel
      .onChange(of: rx.dcs) { rx.adjust() }
      .onChange(of: rx.soft) { rx.adjust() }
      .onChange(of: rx.mode) { _, m in
        step = m == 1 ? 100000 : 1000
        if !rx.scanning { rx.adjust() }
      }
      .onChange(of: rx.second) { rx.adjust() }
      .onChange(of: rx.secondaryMode) { rx.adjust() }
      .onChange(of: rx.secondaryOffset) { rx.adjust() }
      .onChange(of: rx.secondaryVolume) { rx.adjust() }
  }

  private var adjustablePanel: some View {
    channelPanel
      .onChange(of: rx.gain) { rx.adjust(gainChanged: true) }
      .onChange(of: rx.volume) { rx.adjust() }
      .onChange(of: rx.muted) { rx.adjust() }
  }

  private var tuningPanel: some View {
    adjustablePanel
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
  }

  var body: some View {
    tuningPanel
      .alert("Frequency in MHz", isPresented: $edit) {
        TextField("99.9", text: $input).keyboardType(.decimalPad)
        Button("Tune") {
          if let n = Double(input.replacingOccurrences(of: ",", with: ".")), (0.5...1766).contains(n) {
            rx.tune(Int((n * 1e6).rounded()))
          } else {
            rx.message = "Check the receiver frequency range."
          }
        }
        Button("Cancel", role: .cancel) {}
      }
      .onChange(of: showTraffic) { _, visible in sdr_chart(visible) }
      .fullScreenCover(isPresented: $showTraffic) { TrafficPanel(options: $tracking, weather: rx.decoder == 2, rx: rx) }
      .sheet(isPresented: $showBand) { OccupancyPanel() }
      .sheet(isPresented: $showHelp) { help }
      .sheet(isPresented: $showBookmarks) { Bookmarks(rx: rx) }
      .sheet(isPresented: $showRecordings) { Recordings(rx: rx) }
      .onChange(of: timestamps, initial: true) { rx.timestamps = timestamps }
      .onChange(of: history) { rx.clipEnd = 0; rx.clipLength = 0; configureHistory() }
      .onChange(of: historyIQ) { configureHistory() }
      .onChange(of: rx.state) { _, state in
        if state == 2 {
          tracking.pan = [0, 0]
          tracking.selected = ""
          tracking.follow = false
          _ = tracking.data(13)
          configureHistory()
        }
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
      if args.contains("--receiver-options") {
        showReceiver = true
      } else if args.contains("--network-pair") {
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
      if history > 0 {
        Toggle("Tap waterfall to rewind", isOn: $rewindWaterfall)
        if historyIQ && rewindWaterfall { Toggle("Tune I/Q at tap", isOn: $tuneIQ) }
      }
      if history > 0 && rx.state == 2 {
        Divider()
        Button("Replay last transmission") { _ = sdr_last_call(); showReplay = false }
          .disabled(rx.calls.isEmpty)
        if !rx.calls.isEmpty {
          Menu("Recent transmissions") {
            let now = rx.callClock
            ForEach(rx.calls.map { now - min(now, UInt64($0)) }, id: \.self) { start in
              Button(rx.callLabel(now - start)) {
                _ = sdr_call_at(start)
                showReplay = false
              }
            }
          }
        }
        if rx.calls.isEmpty { Text("Enable squelch and wait for a transmission to finish.").font(.caption) }
        Stepper("End \(rx.clipEnd) s ago", value: $rx.clipEnd, in: 0...(history-1))
          .onChange(of: rx.clipEnd) { rx.clipLength = min(rx.clipLength, history-rx.clipEnd) }
        Stepper(rx.clipLength == 0 ? "Length: all" : "Length: \(rx.clipLength) s", value: $rx.clipLength, in: 0...max(0, history-rx.clipEnd))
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
      Button {
        rx.locked.toggle()
      } label: { Image(systemName: rx.locked ? "lock.fill" : "lock.open") }
        .accessibilityLabel(rx.locked ? "Unlock tuning" : "Lock tuning").disabled(rx.scanning)
      Button { showReceiver = true } label: { Image(systemName: "slider.horizontal.3") }
        .accessibilityLabel("Receiver options")
        .popover(isPresented: $showReceiver) { receiverOptions }
      Picker("Source", selection: $rx.source) {
        Text("RTL-SDR USB").tag(0)
        Text("Demo").tag(1)
        Text("rtl_tcp").tag(3)
        Text("SDR++ server").tag(4)
        if rx.source == 2 { Text("Replay").tag(2) }
      }
      .disabled(rx.active || rx.reconnecting || rx.locked)
      Button {
        if rx.active || rx.reconnecting { rx.stop() } else { rx.start() }
      } label: {
        Label(rx.reconnecting ? "Cancel" : (rx.active ? "Stop" : "Start"), systemImage: rx.active || rx.reconnecting ? "stop.fill" : "play.fill")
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
        Toggle("Priority monitor", isOn: $rx.priority).onChange(of: rx.priority) { rx.adjust() }
        if rx.priority { Text("Mix channel 2 only when its squelch opens.").font(.caption) }
      }
      if rx.second {
        Text(String(format: "%.6f MHz   %.1f dBFS", Double(rx.hz + rx.secondaryOffset) / 1e6, rx.secondaryLevel))
        Picker("Channel 2 mode", selection: $rx.secondaryMode) {
          ForEach(Receiver.modes.indices, id: \.self) { i in Text(Receiver.modes[i]).tag(i) }
        }.pickerStyle(.segmented)
        WidthControl(mode: rx.secondaryMode, width: rx.secondaryBandwidth) {
          rx.setWidth($0, secondChannel: true)
        }.disabled(!rx.canResize)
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

  @ViewBuilder private var widthChoice: some View {
    if rx.decoder == 0 && !rx.groupEnabled {
      WidthControl(mode: rx.mode, width: graphWidth ?? rx.bandwidth) { rx.setWidth($0) }
        .disabled(!rx.canResize)
    }
  }

  private var stepChoice: some View {
    Picker("Step", selection: $step) {
      ForEach([100, 1000, 5000, 12500, 25000, 50000, 100000, 200000, 1_000_000], id: \.self) {
        value in
        Text("Step \(ChannelWidth.label(value))").tag(value)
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
      if rx.state == 2 && !rx.issue.isEmpty { Text(rx.issue).foregroundStyle(.orange) }
      if !rx.station.isEmpty { Text(rx.station).foregroundStyle(accent).bold() }
      Spacer()
      Text(String(format: "%.3f MS/s",Double(rx.sampleRate)/1e6))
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
        Text(rx.active && rx.gainLimit >= 0 ? String(format: "Auto %.1f dB", Double(rx.gainLimit) / 10) : "Auto").tag(-1)
        ForEach([0, 77, 144, 197, 254, 297, 364, 402, 445, 496], id: \.self) { db in
          Text("\(Double(db)/10,format:.number) dB").tag(db)
        }
      }
    }.disabled(rx.source != 0 || rx.direct != 0)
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
      Button("Mark", systemImage: "bookmark") { _ = sdr_mark() }
      Button("End recording") { rx.record(baseband: false) }.tint(.red)
    }
  }

  private var help: some View {
    NavigationStack {
      List {
        Section("Direct USB") {
          Button("Open driver settings") {
            if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
          }
          Text("Enable sdr-rs under Drivers. Connect the RTL-SDR with the antenna attached, select RTL-SDR USB and tap Start. If you already use RTLBridge, enable only one driver at a time.")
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
            "sdr-rs is based on SDR++ by Alexandre Rouma and contributors. The iPad driver is adapted from RTLBridge, copyright 2026 Arved Viehweger."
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

private struct ScanPanel: View {
  @ObservedObject var rx: Receiver
  @Environment(\.dismiss) private var dismiss
  @AppStorage("radioBookmarks") private var saved = Data()
  @State private var low = "88.1"
  @State private var high = "107.9"
  @State private var spacing = 200
  @State private var threshold = -45.0
  @State private var adaptive = false
  @State private var error = ""

  private func begin(bookmarks: Bool) {
    guard rx.state == 2, rx.tunable, !rx.second, rx.recording == nil else { return }
    if bookmarks {
      let list = RadioLibrary.presets(saved)
      guard !list.isEmpty && list.count <= 4096 else { error = "Save 1 to 4096 bookmarks first."; return }
      let frequencies = list.map { UInt32($0.hz) }
      let modes = list.map { UInt32($0.mode) }
      rx.scanning = sdr_scan_list(frequencies, modes, UInt32(list.count), Float(threshold), adaptive)
    } else {
      guard let a = RadioLibrary.toHz(low), let b = RadioLibrary.toHz(high), a <= b else {
        error = "Enter a range from 24 to 1766 MHz."; return
      }
      rx.scanning = sdr_scan(a, b, UInt32(spacing * 1000), Float(threshold), adaptive)
    }
    if rx.scanning { rx.weather = false; rx.held = false; rx.sendLockouts(); dismiss() }
  }

  var body: some View {
    VStack(alignment: .leading, spacing: 12) {
      Text("Scan").font(.headline)
      HStack {
        TextField("Start MHz", text: $low)
        TextField("End MHz", text: $high)
        Text("MHz")
      }.textFieldStyle(.roundedBorder).keyboardType(.decimalPad)
      LabeledContent("Scan step") {
        Picker("Scan step", selection: $spacing) {
          ForEach([1, 5, 10, 25, 50, 100, 200, 500], id: \.self) { k in Text("\(k) kHz").tag(k) }
        }.labelsHidden().pickerStyle(.menu)
      }
      Toggle("Adaptive scan", isOn: $adaptive)
      if !adaptive {
        Text("Hold at \(Int(threshold)) dBFS")
        Slider(value: $threshold, in: -110...0, step: 1)
      }
      if !error.isEmpty { Text(error).foregroundStyle(.orange) }
      Button("Find strongest NOAA channel") {
        if sdr_weather() { rx.scanning = true; rx.weather = true; dismiss() }
      }
      if !rx.excluded.isEmpty || !rx.temporary.isEmpty {
        Menu("Restore excluded frequency") {
          ForEach(rx.excluded.union(rx.temporary).sorted(), id: \.self) { hz in
            Button("\(hz) Hz") { rx.temporary.remove(hz); rx.excluded.remove(hz); rx.sendLockouts() }
          }
        }
      }
      Button("Scan range") { begin(bookmarks: false) }
      Button("Scan bookmarks") { begin(bookmarks: true) }
    }.padding().frame(idealWidth: 320).buttonStyle(.bordered)
  }
}

private struct SignalHistory: View {
  let points: [SignalPoint]
  var body: some View {
    VStack(alignment: .leading) {
      line("SNR", "dB", \.snr)
      line("Near full scale", "%", \.clip)
      line("Requested gain", "dB", \.gain)
      if let p = points.first, p.messages >= 0 {
        line("ADS-B", "msg/s", \.messages)
        line("Aircraft", "", \.aircraft)
        line("Farthest", "NM", \.range_nm)
      }
    }.font(.caption.monospacedDigit())
  }

  @ViewBuilder private func line(_ label: String, _ unit: String, _ key: KeyPath<SignalPoint, Float>) -> some View {
    if let current = points.first?[keyPath: key], current >= 0 {
      Text(label + String(format: " %.2f ", current) + unit)
      Canvas { context, size in
        let top = max(0.01, points.map { $0[keyPath: key] }.max() ?? 0)
        var path = Path()
        var start = true
        for (i, point) in points.enumerated() {
          let value = point[keyPath: key]
          if value < 0 { start = true; continue }
          let p = CGPoint(x: size.width * (1 - CGFloat(i)/59), y: size.height * (1 - CGFloat(value/top)))
          if start { path.move(to: p) } else { path.addLine(to: p) }
          start = false
        }
        context.stroke(path, with: .color(.primary), lineWidth: 1.5)
      }.frame(height: 28)
    }
  }
}
