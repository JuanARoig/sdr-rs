import SwiftUI

// One compact RGB row per FFT update. No interpolation between frequency bins.
struct Trace {
  static let width = 1024
  static let height = 256
  static let palette: [[UInt8]] = (0...100).map { i in
    let stops = [
      [5, 15, 30], [13, 47, 91], [0, 148, 189], [68, 235, 203], [255, 207, 66], [255, 93, 39],
    ]
    let a = min(i / 20, 4)
    let t = i - 20 * a
    var rgb: [UInt8] = []
    for ch in 0...2 {
      let x = stops[a][ch] * (20 - t)
      let y = stops[a + 1][ch] * t
      rgb.append(UInt8((x + y) / 20))
    }
    return rgb
  }

  var levels = [Float]()
  var image: CGImage?
  private var pixels = Data(repeating: 0, count: width * height * 3)

  private(set) var times = [UInt64]()
  private(set) var utc = [Int]()
  mutating func push(_ bins: [Float], samples: UInt64, timestamps: Bool) {
    guard bins.count == Self.width else { return }
    if timestamps {
      utc.insert(Int(Date().timeIntervalSince1970) % 86400, at: 0)
      if utc.count > Self.height { utc.removeLast() }
    } else if !utc.isEmpty { utc.removeAll() }
    times.insert(samples, at: 0)
    if times.count > Self.height { times.removeLast() }
    var row = [UInt8]()
    row.reserveCapacity(Self.width * 3)
    if levels.isEmpty { levels = Array(repeating: -100, count: Self.width) }
    for i in bins.indices {
      let level = bins[i].isFinite ? min(0, max(-100, bins[i])) : -100
      levels[i] = max(level, 0.8 * levels[i] + 0.2 * level)
      row.append(contentsOf: Self.palette[min(100, max(0, Int((level + 85) * 1.45)))])
    }
    pixels.removeLast(row.count)
    pixels.insert(contentsOf: row, at: 0)
    guard let data = CGDataProvider(data: pixels as CFData) else { return }
    image = CGImage(
      width: Self.width, height: Self.height, bitsPerComponent: 8,
      bitsPerPixel: 24, bytesPerRow: Self.width * 3, space: CGColorSpaceCreateDeviceRGB(),
      bitmapInfo: CGBitmapInfo(rawValue: 0), provider: data,
      decode: nil, shouldInterpolate: false, intent: .defaultIntent)
  }
}

struct Spectrum: View {
  @AppStorage("appearance") private var appearance = 0
  @AppStorage("spectrumSplit") private var split = 0.5
  @AppStorage("plan") private var plan = 7
  @AppStorage("measure") private var measure = false
  @State private var bands = [BandPlan.Band]()
  @State private var pins: [Int?] = [nil, nil]
  @State private var next = 0
  @State private var dragStart: Double?
  @State private var pointerY: CGFloat?
  let trace: Trace
  let hz: Int
  let mode: Int
  let bandwidth: Int
  let resize: ((Int) -> Void)?
  private enum Motion {
    case pending, ignore, pan(Int), edge(ChannelWidth.Grip)
  }
  @GestureState private var touching = false
  @State private var motion = Motion.pending
  @Binding var draft: Int?
  private var shownWidth: Int { draft ?? bandwidth }
  let step: Int
  let rate: Int
  let second: Int?
  let capture: Int
  let calls: [UInt32]
  let replay: ((Int, Int) -> Void)?
  let tune: (Int, Int?, Bool) -> Void
  @State private var zoom = 1.0
  @GestureState private var magnification = 1.0
  private let span = 1_024_000
  private var inputSpan: Int { rate > 0 ? rate : span }
  private var visibleSpan: Int { Int(Double(inputSpan) / min(16, max(1, zoom * magnification))) }
  private var center: Int {
    let margin = (inputSpan - visibleSpan) / 2
    return min(capture + margin, max(capture - margin, hz))
  }
  private func x(_ width: CGFloat, _ bin: Int) -> CGFloat {
    let delta = capture - inputSpan / 2 - center + bin * inputSpan / Trace.width
    return width * (0.5 + CGFloat(delta) / CGFloat(visibleSpan))
  }

  private func handle(at point: CGPoint, width: CGFloat, height: CGFloat) -> Int? {
    guard resize != nil, !measure, point.y >= 0, point.y <= height, width > 0 else { return nil }
    let scale = width / CGFloat(visibleSpan)
    let shift = CGFloat(sdr_channel_shift(UInt32(mode), UInt32(bandwidth)))
    let middle = width / 2 + scale * (CGFloat(hz - center) + shift)
    let half = scale * CGFloat(bandwidth) / 2
    // For narrow signals, leave the rest of the carrier available for tuning.
    guard half >= 22 || abs(point.y - height / 2) <= 22 else { return nil }
    return ChannelWidth.edge(mode, x: point.x, left: middle-half, right: middle+half)
  }

  private func handles(_ c: inout GraphicsContext, _ middle: CGFloat, _ bw: CGFloat,
                       _ height: CGFloat, _ width: CGFloat, _ color: Color) {
    for side in [-1, 1] {
      if (mode == 3 && side < 0) || (mode == 4 && side > 0) { continue }
      let x = middle + CGFloat(side) * bw / 2
      rule(&c, x, 0, x, height, color.opacity(0.6))
      let length = min(28, height)
      let grip = CGRect(x: x-2, y: (height-length)/2, width: 4, height: length)
      c.fill(Path(roundedRect: grip, cornerRadius: 2), with: .color(color))
    }
    if let draft {
      let x = min(width - 60, max(60, middle))
      c.fill(Path(roundedRect: CGRect(x:x-55, y:3, width:110, height:26), cornerRadius:7), with: .color(.black.opacity(0.85)))
      c.draw(Text(ChannelWidth.label(draft)).font(.callout.monospacedDigit().bold()).foregroundStyle(.white),
             at: CGPoint(x:x, y:16))
    }
  }

  var body: some View {
    GeometryReader { frame in
      let axis: CGFloat = plan < 0 ? 29 : 52
      let usable = max(frame.size.height - axis, 1)
      let h = usable * CGFloat(min(0.9, max(0.1, split)))
      Canvas { c, size in
        let w = size.width
        let marker = w * (0.5 + CGFloat(hz - center) / CGFloat(visibleSpan))
        let shift = CGFloat(sdr_channel_shift(UInt32(mode), UInt32(shownWidth)))
        let passband = marker + w * shift / CGFloat(visibleSpan)
        let bw = max(2, w * CGFloat(shownWidth) / CGFloat(visibleSpan))
        let mint = appearance == 1 ? Color(red: 0, green: 0.39, blue: 0.34) : Color(red: 0.28, green: 0.93, blue: 0.80)
        if let offset = second {
          let mark = marker + w * CGFloat(offset) / CGFloat(visibleSpan)
          rule(&c, mark, 0, mark, h, .orange)
          if mark > 0 && mark < w { label(&c, "2", mark, 12) }
        }
        let ticks = w < 550 ? 4 : 8
        for n in 0...ticks {
          let x = w * CGFloat(n) / CGFloat(ticks)
          let mhz = Double(center - visibleSpan / 2 + visibleSpan * n / ticks) / 1e6
          rule(&c, x, 0, x, h, .primary.opacity(0.13))
          label(&c, String(format: "%.3f", mhz), min(w - 30, max(30, x)), h + 14)
        }
        for step in 1...4 {
          let y = h * CGFloat(step) / 5
          rule(&c, 0, y, w, y, .primary.opacity(0.13))
          label(&c, "-\(step*20)", 20, y - 9)
        }
        if plan >= 0 { drawBands(&c, w, h + 25) }
        if let image = trace.image {
          let rect = CGRect(x: x(w, 0), y: h + axis, width: x(w, Trace.width) - x(w, 0), height: max(0, size.height - h - axis))
          c.draw(Image(decorative: image, scale: 1), in: rect)
        }
        c.fill(
          Path(CGRect(x: passband - bw / 2, y: 0, width: bw, height: h)),
          with: .color(mint.opacity(0.11)))
        var signal = Path()
        for (n, db) in trace.levels.enumerated() {
          let p = CGPoint(x: x(w, n), y: h * CGFloat(-db) / 100)
          if n == 0 { signal.move(to: p) } else { signal.addLine(to: p) }
        }
        c.stroke(signal, with: .color(appearance == 1 ? .blue : .cyan), lineWidth: 1.25)
        signal.addLine(to: CGPoint(x: x(w, Trace.width), y: h))
        signal.addLine(to: CGPoint(x: x(w, 0), y: h))
        c.fill(signal, with: .color(.cyan.opacity(0.11)))
        rule(&c, marker, 0, marker, h, mint)
        if resize != nil && !measure { handles(&c, passband, bw, h, w, mint) }
        if measure { drawCursors(&c, w, h) }
        if let latest = trace.times.first {
          for age in calls {
            let distance = UInt64(age) * UInt64(max(1,rate)) / 1000
            if distance <= latest, let row = trace.times.firstIndex(where: { $0 <= latest - distance }) {
              let y = h + axis + CGFloat(row) / CGFloat(Trace.height) * (size.height-h-axis)
              rule(&c, 0, y, 20, y, .yellow)
            }
          }
        }
        if !trace.utc.isEmpty { drawTimes(&c, h + axis, size.height) }
        if let y = pointerY, y >= h + axis, dragStart == nil {
          c.fill(
            Path(CGRect(x: passband - bw / 2, y: h + axis, width: bw, height: size.height - h - axis)),
            with: .color(mint.opacity(0.11)))
          rule(&c, marker, h + axis, marker, size.height, mint.opacity(0.65))
        }
      }
      .background(appearance == 1 ? Color.white : (appearance == 2 ? Color.black : Color(red: 0.023, green: 0.06, blue: 0.106)))
      .clipShape(RoundedRectangle(cornerRadius: 16))
      .simultaneousGesture(
        MagnifyGesture().updating($magnification) { value, state, _ in state = value.magnification }
          .onChanged { _ in motion = .ignore; draft = nil }
          .onEnded { value in zoom = min(16, max(1, zoom * value.magnification)) })
      .simultaneousGesture(
        DragGesture(minimumDistance: 0)
          .updating($touching) { _, down, _ in down = true }
          .onChanged { value in
            move(value, width: frame.size.width, height: h)
          }
          .onEnded { value in
            defer { motion = .pending; draft = nil }
            switch motion {
            case .edge(let grip):
              // Commit once, from the final touch coordinate, even if a preview frame was missed.
              if grip.frequency == hz && grip.mode == mode && !measure && draft != nil {
                resize?(grip.width(at: value.translation.width))
              }
            case .pending:
              if hypot(value.translation.width, value.translation.height) < 10 {
                tap(value.startLocation, size: frame.size, h: h, axis: axis)
              }
            case .pan, .ignore: break
            }
          })
      .onChange(of: touching) { if !touching { motion = .pending; draft = nil } }
      .onContinuousHover { phase in
        if case let .active(point) = phase { pointerY = point.y } else { pointerY = nil }
      }
      Capsule()
        .fill(.primary.opacity(dragStart == nil ? 0.65 : 1))
        .frame(width: 54, height: 4)
        .frame(width: frame.size.width, height: 34)
        .contentShape(Rectangle())
        .gesture(
          DragGesture(minimumDistance: 0, coordinateSpace: .global)
            .onChanged { value in
              let start = dragStart ?? split
              dragStart = start
              split = min(0.9, max(0.1, start + Double(value.translation.height / usable)))
            }
            .onEnded { _ in dragStart = nil }
        )
        .accessibilityLabel("Spectrum height")
        .accessibilityValue("\(Int(split * 100)) percent")
        .accessibilityAdjustableAction { direction in
          split = min(0.9, max(0.1, split + (direction == .increment ? 0.05 : -0.05)))
        }
        .position(x: frame.size.width / 2, y: h + axis)
    }
    .onChange(of: plan, initial: true) {
      let loaded: BandPlan? = plan >= 0 ? TrafficOptions().read(12, Double(plan)) : nil
      bands = loaded?.bands ?? []
    }
    .onChange(of: mode) { motion = touching ? .ignore : .pending; draft = nil }
    .onChange(of: measure) { pins = [nil, nil]; next = 0 }
    .accessibilityLabel("Spectrum and waterfall")
  }
  private func tap(_ point: CGPoint, size: CGSize, h: CGFloat, axis: CGFloat) {
    let delta = (point.x / max(size.width, 1) - 0.5) * CGFloat(visibleSpan)
    if measure && point.y <= h {
      pins[next] = center + Int(delta.rounded())
      next = 1 - next
      return
    }
    if handle(at: point, width: size.width, height: h) != nil { return }
    let frequency = Int((Double(center) + Double(delta)).rounded() / 1000.0 + 0.5) * 1000
    if let replay, point.y > h + axis {
      let row = Int((point.y - h - axis) * CGFloat(Trace.height) / max(1, size.height - h - axis))
      replay(row, frequency)
    } else { tune(frequency, nil, point.y <= h) }
  }

  // A touch has one owner until lift. A resize must never finish as a tap or a pan.
  private func move(_ value: DragGesture.Value, width: CGFloat, height: CGFloat) {
    let dx = value.translation.width, dy = value.translation.height
    if case .pending = motion {
      if let edge = handle(at: value.startLocation, width: width, height: height) {
        motion = .edge(ChannelWidth.Grip(frequency: hz, mode: mode, start: bandwidth,
                                         side: edge, pixels: width, span: visibleSpan))
      } else {
        guard hypot(dx, dy) >= 10 else { return }
        motion = (measure && value.startLocation.y <= height) || abs(dx) <= 1.5 * abs(dy)
          ? .ignore : .pan(hz)
      }
    }
    switch motion {
    case .edge(let grip):
      if draft == nil {
        if abs(dy) > 6 && abs(dy) > abs(dx) { motion = .ignore; return }
        guard abs(dx) >= 1 else { return }
      }
      draft = grip.width(at: dx)
    case .pan(let start):
      let next = RadioLibrary.drag(start, dx, width, visibleSpan, step)
      if next != hz { tune(next, start, false) }
    case .pending, .ignore: break
    }
  }

  private func drawBands(_ c: inout GraphicsContext, _ width: CGFloat, _ y: CGFloat) {
    for band in bands {
      guard let (left, right) = band.window(center, visibleSpan) else { continue }
      let rect = CGRect(x: left*width, y: y, width: (right-left)*width, height: 20)
      let color: Color
      switch band.type {
      case "amateur", "amateur1": color = .green
      case "aviation", "aircraft": color = .blue
      case "broadcast": color = .orange
      case "marine", "marine1": color = .teal
      default: color = .purple
      }
      c.fill(Path(rect), with: .color(color.opacity(0.28)))
      guard rect.width > 18 else { continue }
      let text = c.resolve(Text(band.name).font(.caption.bold()).foregroundStyle(.primary))
      if text.measure(in: CGSize(width: 2000, height: 20)).width + 4 <= rect.width {
        c.draw(text, at: CGPoint(x: rect.midX, y: rect.midY))
      }
    }
  }
  private func drawCursors(_ c: inout GraphicsContext, _ width: CGFloat, _ h: CGFloat) {
    var values = [Float]()
    for i in pins.indices {
      guard let f = pins[i], let bin = BandPlan.bin(f, capture, inputSpan, trace.levels.count) else { continue }
      let x = width * (0.5 + Double(f-center) / Double(visibleSpan))
      guard x >= 0 && x < width else { continue }
      values.append(trace.levels[bin])
      rule(&c, x, 0, x, h, i == 0 ? .mint : .orange)
      label(&c, i == 0 ? "A" : "B", x, h - 10)
    }
    var caption = "Tap two points on the spectrum"
    if values.count == 2, let a = pins[0], let b = pins[1] {
      caption = String(format: "B − A   %+ld Hz   %+.1f dB", b-a, values[1]-values[0])
    }
    c.draw(Text(caption).font(.caption.monospaced().bold()), at: CGPoint(x: width/2, y: 13))
  }
  private func drawTimes(_ c: inout GraphicsContext, _ top: CGFloat, _ bottom: CGFloat) {
    var previous = -1
    for y in stride(from: top + 12, to: bottom - 6, by: 46) {
      let index = Int((y-top) * CGFloat(Trace.height) / max(1, bottom-top))
      guard index < trace.utc.count else { break }
      let t = trace.utc[index]
      if previous == t { continue }
      previous = t
      let s = String(format: "%02d:%02d:%02dZ", t/3600, t/60%60, t%60)
      c.fill(Path(CGRect(x: 1, y: y-8, width: 76, height: 16)), with: .color(.black.opacity(0.7)))
      c.draw(Text(s).font(.caption.monospaced()).foregroundStyle(.white), at: CGPoint(x: 39, y: y))
    }
  }
  private func rule(
    _ c: inout GraphicsContext, _ x: CGFloat, _ y: CGFloat, _ xx: CGFloat, _ yy: CGFloat,
    _ color: Color
  ) {
    var line = Path()
    line.move(to: CGPoint(x: x, y: y))
    line.addLine(to: CGPoint(x: xx, y: yy))
    c.stroke(line, with: .color(color))
  }
  private func label(_ c: inout GraphicsContext, _ s: String, _ x: CGFloat, _ y: CGFloat) {
    c.draw(
      Text(s).font(.system(size: 11, design: .monospaced)).foregroundStyle(.secondary),
      at: CGPoint(x: x, y: y))
  }
}
