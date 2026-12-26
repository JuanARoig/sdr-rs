import SwiftUI

// Render on demand. The radio worker never draws, serializes or writes an export.
struct TrafficOptions: Encodable {
  var ring = 7, minutes = 1, trail = 8, sort = 4
  var pan = [0.0, 0.0]
  var selected = "", query = "", codes = "", lat = "", lon = ""
  var labels = true, reverse = false, selected_only = false

  func data(_ action: UInt32, _ width: Double = 0, _ height: Double = 0) -> Data? {
    guard let bytes = try? JSONEncoder().encode(self) else { return nil }
    return String(decoding: bytes, as: UTF8.self).withCString { text in
      guard let ptr = sdr_traffic(action, text, width, height) else { return nil }
      return Data(bytes: ptr, count: strlen(ptr))
    }
  }
  func read<T: Decodable>(_ action: UInt32, _ width: Double = 0, _ height: Double = 0) -> T? {
    guard let bytes = data(action, width, height) else { return nil }
    return try? JSONDecoder().decode(T.self, from: bytes)
  }
  static let codes: [Int16] = TrafficOptions().read(6) ?? []
  static let rings: [Double] = TrafficOptions().read(7) ?? []
  static func occupancy(_ minutes: Int) -> [[Double]] {
    TrafficOptions().read(5, Double(minutes)) ?? []
  }
  mutating func zoom(_ step: Int) {
    ring = max(0, min(Self.rings.count - 1, ring - step))
  }
}

private struct Target: Decodable, Identifiable {
  let id, name, detail: String
  let point: [Double]?
}
private struct Symbol: Decodable {
  let id, label: String
  let pos: [Double]
  let corner, vector: [Double]?
  let direction: Double?
  let trail: [[Double]]
  let faded: Bool
  var labelWidth: Double { Double(label.split(separator: "\n").map(\.count).max() ?? 0) * 8 + 8 }
}
private struct Plot: Decodable {
  let rows: [Target], marks: [Symbol]
  let origin, range: [Double]
  let spacing: Double
  let center, summary: String
  let receiver, air, highlight: Bool
}
private struct ReportLine: Decodable {
  let utc, message: String
  let matched: Bool
}

private func point(_ p: [Double]) -> CGPoint { CGPoint(x: p[0], y: p[1]) }

private struct Chart: View {
  var plot: Plot
  @Binding var options: TrafficOptions
  @State private var start: [Double]?

  private func draw(_ g: inout GraphicsContext, _ size: CGSize) {
    let center = point(plot.origin)
    func line(_ points: [CGPoint], _ color: Color, _ width: Double = 1) {
      var path = Path()
      path.addLines(points)
      g.stroke(path, with: .color(color), lineWidth: width)
    }
    func dot(_ p: CGPoint, _ r: Double, _ color: Color) {
      g.fill(Path(ellipseIn: CGRect(x: p.x-r, y: p.y-r, width: 2*r, height: 2*r)), with: .color(color))
    }
    let grid = Color.teal.opacity(0.32)
    for n in 1...3 {
      let r = plot.spacing * Double(n)
      g.stroke(Path(ellipseIn: CGRect(x: center.x-r, y: center.y-r, width: 2*r, height: 2*r)),
               with: .color(grid))
    }
    line([CGPoint(x: 0, y: center.y), CGPoint(x: size.width, y: center.y)], grid)
    line([CGPoint(x: center.x, y: 0), CGPoint(x: center.x, y: size.height)], grid)
    if plot.receiver { dot(center, 3, .white) }
    for t in plot.marks {
      let p = point(t.pos)
      let ink: Color = t.faded ? .gray : t.id == options.selected ? .yellow : .mint
      for old in t.trail { dot(point(old), 1.7, .gray) }
      if let end = t.vector { line([p, point(end)], ink, 2) }
      if let a = t.direction {
        let x = sin(a * .pi/180), y = -cos(a * .pi/180)
        var path = Path()
        path.addLines([CGPoint(x: p.x+8*x, y: p.y+8*y), CGPoint(x: p.x-5*x+4*y, y: p.y-5*y-4*x),
                       CGPoint(x: p.x-5*x-4*y, y: p.y-5*y+4*x)])
        path.closeSubpath()
        g.fill(path, with: .color(ink))
      } else { dot(p, 4, ink) }
      if let box = t.corner {
        let end = box[0] < p.x ? box[0]+t.labelWidth-4 : box[0]
        line([p, CGPoint(x: p.x, y: box[1]+9), CGPoint(x: end, y: box[1]+9)], .gray)
        g.draw(Text(t.label).font(.system(size: 12, design: .monospaced)).foregroundStyle(ink),
               at: CGPoint(x: box[0]+4, y: box[1]), anchor: .topLeading)
      }
    }
    for (name, x, y) in [("N",size.width/2,12.0),("S",size.width/2,size.height-12),
                          ("W",12.0,size.height/2),("E",size.width-12,size.height/2)] {
      g.draw(Text(name).font(.caption.bold()).foregroundStyle(.white), at: CGPoint(x:x,y:y))
    }
  }
  var body: some View {
    Canvas(renderer: draw)
      .background(Color(red: 0.02, green: 0.09, blue: 0.12)).clipped()
      .contentShape(Rectangle())
      .onTapGesture(coordinateSpace: .local) { p in
        var best = 22.0
        options.selected = ""
        for t in plot.marks {
          if let c = t.corner, CGRect(x: c[0], y: c[1], width: t.labelWidth, height: plot.air ? 34 : 19).contains(p) {
            options.selected = t.id
            break
          }
          let d = hypot(p.x-t.pos[0], p.y-t.pos[1])
          if d < best { best = d; options.selected = t.id }
        }
      }
      .gesture(DragGesture().onChanged { value in
        guard plot.spacing > 0, TrafficOptions.rings.indices.contains(options.ring) else { return }
        let origin = start ?? options.pan
        if start == nil { start = origin }
        let unit = TrafficOptions.rings[options.ring] / plot.spacing
        options.pan = [origin[0]+value.translation.width*unit, origin[1]+value.translation.height*unit]
      }.onEnded { _ in start = nil })
      .simultaneousGesture(MagnifyGesture().onEnded { gesture in
        if abs(log2(gesture.magnification)) > 0.22 { options.zoom(gesture.magnification > 1 ? 1 : -1) }
      })
  }
}

struct TrafficPanel: View {
  @Binding var options: TrafficOptions
  var weather: Bool
  @Environment(\.dismiss) private var dismiss
  @State private var tab = 0
  @State private var chartSize = CGSize(width: 1, height: 1)
  @State private var search = ""
  @State private var note = ""
  private let sorts = ["Callsign", "Altitude", "Speed", "Distance", "Last heard"]
  private let sectors = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"]

  var body: some View {
    NavigationStack {
      VStack {
        if !weather {
          Picker("Display", selection: $tab) {
            Text("Map").tag(0)
            Text("Targets").tag(1)
            Text("Range").tag(2)
            Text("Reports").tag(3)
          }.pickerStyle(.segmented)
        }
        if weather || tab == 3 { history }
        else {
          TimelineView(.periodic(from: .now, by: 0.5)) { _ in
            if let plot: Plot = options.read(0, chartSize.width, chartSize.height) {
              Text(plot.summary.isEmpty ? "Waiting for decoder" : plot.summary).font(.caption.monospacedDigit())
              if tab == 0 { map(plot) }
              else if tab == 1 { targets(plot) }
              else { coverage(plot) }
            }
          }
        }
      }.padding(.horizontal)
      .navigationTitle(weather ? "Weather reports" : "Radio tracking")
      .navigationBarTitleDisplayMode(.inline)
      .toolbar { Button("Done") { dismiss() } }
    }
  }
  private func map(_ plot: Plot) -> some View {
    VStack {
      HStack {
        Button("Zoom out", systemImage: "minus.magnifyingglass") { options.zoom(-1) }.labelStyle(.iconOnly)
        Picker("Range rings", selection: $options.ring) {
          ForEach(TrafficOptions.rings.indices, id: \.self) { i in
            Text("\(TrafficOptions.rings[i].formatted()) NM per ring").tag(i)
          }
        }
        Button("Zoom in", systemImage: "plus.magnifyingglass") { options.zoom(1) }.labelStyle(.iconOnly)
        Button("Recenter") { options.pan = [0,0] }
        Spacer()
        Menu("Display") {
          Toggle("Labels", isOn: $options.labels)
          // Explicit submenus keep the titles visible when SwiftUI flattens pickers.
          Menu(TrackMenu.historyTitle(options.trail)) {
            Picker("History dots", selection: $options.trail) {
              ForEach(TrackMenu.history, id: \.self) { n in
                Text(n == 0 ? "Off" : "\(n)").tag(n)
              }
            }.pickerStyle(.inline)
          }
          Menu(TrackMenu.predictionTitle(options.minutes)) {
            Picker("Predicted track", selection: $options.minutes) {
              ForEach(TrackMenu.predictions, id: \.self) { n in
                Text(n == 0 ? "Off" : "\(n) min").tag(n)
              }
            }.pickerStyle(.inline)
          }
          Toggle("Predict selected only", isOn: $options.selected_only)
        }
      }
      Chart(plot: plot, options: $options)
        .onGeometryChange(for: CGSize.self) { $0.size } action: { chartSize = $0 }
      Text("North up   \(plot.center)").font(.caption)
      if plot.air { Text("Altitude in hundreds of feet, + climb, − descent, speed in knots").font(.caption) }
      if let target = plot.rows.first(where: { $0.id == options.selected }) {
        Text(target.detail).font(.callout.monospacedDigit())
      }
      if !options.query.isEmpty { Button("Clear filter “\(options.query)”") { options.query = "" } }
    }
  }
  private func targets(_ plot: Plot) -> some View {
    VStack {
      HStack {
        TextField("Search targets", text: $options.query).textFieldStyle(.roundedBorder)
        Picker("Sort", selection: $options.sort) {
          ForEach(sorts.indices, id: \.self) { i in Text(sorts[i]).tag(i) }
        }
        Button("Reverse order", systemImage: "arrow.up.arrow.down") { options.reverse.toggle() }.labelStyle(.iconOnly)
      }
      List(plot.rows) { t in
        Button {
          options.selected = t.id
          if let p = t.point, plot.spacing > 0, TrafficOptions.rings.indices.contains(options.ring) {
            let scale = TrafficOptions.rings[options.ring] / plot.spacing
            options.pan = [(plot.origin[0]-p[0])*scale, (plot.origin[1]-p[1])*scale]
            tab = 0
          }
        } label: { Text(t.detail).monospacedDigit() }
      }
    }
  }
  private func coverage(_ plot: Plot) -> some View {
    Form {
      Section("Manual receiver location") {
        Text(plot.center).font(.callout.monospacedDigit())
        if !plot.receiver && plot.air {
          Text("The traffic center comes from aircraft positions.").font(.caption)
        }
        TextField("Latitude in decimal degrees", text: $options.lat)
          .onChange(of: options.lat) { options.pan = [0,0] }
        TextField("Longitude in decimal degrees", text: $options.lon)
          .onChange(of: options.lon) { options.pan = [0,0] }
        if !plot.receiver {
          Text("Enter both coordinates for distance and true bearing. Use negative numbers for south and west.")
        }
        Button("Clear position") { options.lat = ""; options.lon = ""; options.pan = [0,0] }
      }
      if plot.receiver {
        Section("Farthest reception by direction") {
          ForEach(sectors.indices, id: \.self) { i in
            LabeledContent(sectors[i], value: String(format: "%.1f NM", plot.range[i]))
          }
          Button("Reset range") { _ = options.data(4) }
        }
      }
    }
  }
  private func export(_ csv: Bool) {
    var v = options
    v.query = search
    let name = "Reports_\(Int(Date().timeIntervalSince1970 * 1000))." + (csv ? "csv" : "json")
    do {
      guard let bytes = v.data(csv ? 3 : 2) else { throw CocoaError(.fileWriteUnknown) }
      try bytes.write(to: URL.documentsDirectory.appending(path: name), options: .withoutOverwriting)
      note = "Saved \(name) in Files"
    } catch { note = error.localizedDescription }
  }
  private var history: some View {
    VStack {
      if weather {
        TextField("SAME areas, e.g. 012086, 012011", text: $options.codes).textFieldStyle(.roundedBorder)
        Text("Matching alerts are highlighted. Do not rely on this for warnings.").font(.caption)
      }
      HStack {
        TextField("Search reports", text: $search).textFieldStyle(.roundedBorder)
        Button("Save CSV") { export(true) }
        Button("Save JSON") { export(false) }
      }
      if !note.isEmpty { Text(note).font(.caption) }
      TimelineView(.periodic(from: .now, by: 1)) { _ in
        let rows: [ReportLine] = reports()
        List(rows.indices, id: \.self) { i in
          VStack(alignment: .leading) {
            Text(rows[i].utc).font(.caption)
            if rows[i].matched { Label("Area match", systemImage: "bell.fill").foregroundStyle(.orange) }
            Text(rows[i].message).monospacedDigit().textSelection(.enabled)
          }
        }
      }
    }
  }
  private func reports() -> [ReportLine] {
    var v = options
    v.query = search
    return v.read(1) ?? []
  }
}

struct OccupancyPanel: View {
  @Environment(\.dismiss) private var dismiss
  @State private var minutes = 5
  var body: some View {
    NavigationStack {
      Picker("Observed window", selection: $minutes) {
        ForEach([1,5,15], id: \.self) { Text("\($0) min") }
      }.pickerStyle(.segmented).padding()
      Text("Share of observed time with squelch open").font(.caption)
      TimelineView(.periodic(from: .now, by: 1)) { _ in
        let rows = TrafficOptions.occupancy(minutes)
        List(rows.indices, id: \.self) { i in
          LabeledContent(String(format: "%.6f MHz", rows[i][0]/1e6),
                         value: String(format: "%.1f%%", rows[i][1])).monospacedDigit()
        }
      }.navigationTitle("Scan occupancy")
        .toolbar { Button("Done") { dismiss() } }
    }
  }
}
