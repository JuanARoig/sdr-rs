import SwiftUI

// Render on demand. The radio worker never draws, serializes or writes an export.
struct TrafficOptions: Encodable {
  var ring = 7, minutes = 1, trail = 8, sort = 4
  var pan = [0.0, 0.0]
  var selected = "", query = "", codes = "", lat = "", lon = ""
  var callsign = true, altitude = true, speed = true, trend = true
  var lower = "", upper = "", follow = false
  var watch = [String]()
  static let plans: [String] = TrafficOptions().read(11) ?? []
  var connected = false, watched_only = false
  var category = "", within = "", runways = ""
  var phase = 0
  var coverage = false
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
  let watched: Bool
}
private struct Symbol: Decodable {
  let id, label: String
  let pos: [Double]
  let corner, vector: [Double]?
  let symbol: [[Double]]
  let direction: Double?
  let links, trail: [[Double]]
  let faded, watched: Bool
  var labelWidth: Double { Double(label.split(separator: "\n").map(\.count).max() ?? 0) * 8 + 8 }
}
private struct Field: Decodable { let label: String; let start, end: [Double] }
private struct Plot: Decodable {
  let fields: [Field]
  let warning: String
  let typical: [Double?]
  let altitudes, levels: [[Double]]
  let rows: [Target], marks: [Symbol]
  let origin, range: [Double]
  let coverage: [[[Double]]]
  let spacing: Double
  let center, summary: String
  let receiver, air, highlight, invalid_limits: Bool
}
private struct ReportLine: Decodable {
  let utc, message: String
  let matched: Bool
  let stamp: UInt64
}

private func point(_ p: [Double]) -> CGPoint { CGPoint(x: p[0], y: p[1]) }

private struct FlightHistory: View {
  let points: [[Double]]
  let unit: String
  var body: some View {
    if points.count > 1 {
      let low = points.map { $0[1] }.min() ?? 0
      let high = points.map { $0[1] }.max() ?? low
      VStack {
        Text(String(format: "%.0f to %.0f %@ (60 s)", low, high, unit)).font(.caption)
        Canvas { context, size in
          var path = Path()
          var last = Double.infinity
          for item in points {
            let x = size.width * (1 - item[0]/60)
            let y = 1 + (size.height-2) * (high-item[1])/max(0.01,high-low)
            let p = CGPoint(x:x,y:y)
            if last-item[0] > 6 { path.move(to:p) } else { path.addLine(to:p) }
            last = item[0]
          }
          context.stroke(path, with:.color(.cyan),lineWidth:1.5)
        }.frame(height:28)
      }
    }
  }
}

private struct Chart: View {
  var plot: Plot
  var size: CGSize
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
    for field in plot.fields {
      let a = point(field.start)
      dot(a, 2, .gray)
      line([a, point(field.end)], .gray, 3)
      g.draw(Text(field.label).font(.caption2.monospaced()).foregroundStyle(.gray), at: a, anchor: .bottomLeading)
    }
    for arc in plot.coverage { line(arc.map(point), .blue.opacity(0.7), 1.5) }
    if plot.receiver { dot(center, 3, .white) }
    for t in plot.marks {
      let p = point(t.pos)
      let ink: Color = t.faded ? .gray : t.id == options.selected ? .yellow : t.watched ? .pink : .mint
      for e in t.links {
        line([CGPoint(x:e[0], y:e[1]), CGPoint(x:e[2], y:e[3])], ink.opacity(e[4]), 1.4)
      }
      for old in t.trail { dot(point(old), 1.7, .gray) }
      if let end = t.vector { line([p, point(end)], ink, 2) }
      if !t.symbol.isEmpty { line(t.symbol.map(point), ink, 1.7) }
      else if let a = t.direction {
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
        let unit = TrafficOptions.rings[options.ring] / plot.spacing
      if options.follow {
        options.pan = [(plot.origin[0]-size.width/2)*unit, (plot.origin[1]-size.height/2)*unit]
        options.follow = false
      }
      let origin = start ?? options.pan
      if start == nil { start = origin }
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
  let rx: Receiver
  @State private var places = UserDefaults.standard.dictionary(forKey: "receiverLocations") as? [String:[String]] ?? [:]
  @State private var location = ""
  @State private var watchID = ""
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
        if !weather && rx.decoder != 8 {
          Picker("Display", selection: $tab) {
            Text("Map").tag(0)
            Text("Targets").tag(1)
            Text("Range").tag(2)
            Text("Reports").tag(3)
          }.pickerStyle(.segmented)
        }
        if weather || rx.decoder == 8 || tab == 3 { history }
        else {
          TimelineView(.periodic(from: .now, by: 0.5)) { _ in
            if let plot: Plot = options.read(0, chartSize.width, chartSize.height) {
              Text(plot.summary.isEmpty ? "Waiting for decoder" : plot.summary).font(.caption.monospacedDigit())
              if !plot.warning.isEmpty { Text(plot.warning).foregroundStyle(.orange) }
              if plot.invalid_limits { Text("Check the altitude limits in Targets").foregroundStyle(.orange) }
            if tab == 0 { map(plot) }
              else if tab == 1 { targets(plot) }
              else { coverage(plot) }
            }
          }
        }
      }.padding(.horizontal)
      .onChange(of: options.runways) { UserDefaults.standard.set(options.runways, forKey: "runwayReferences") }
      .onAppear { options.runways = UserDefaults.standard.string(forKey: "runwayReferences") ?? ""
        options.watch = UserDefaults.standard.stringArray(forKey: "watchIDs") ?? [] }
      .onChange(of: options.watch) { UserDefaults.standard.set(options.watch, forKey: "watchIDs") }
      .onChange(of: places) { UserDefaults.standard.set(places, forKey: "receiverLocations") }
      .navigationTitle(weather ? "Weather reports" : rx.decoder == 8 ? "ACARS reports" : "Radio tracking")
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
        Button("Recenter") { options.follow = false; options.pan = [0,0] }
        Spacer()
        Menu("Display") {
          Toggle("Labels", isOn: $options.labels)
          if plot.air {
            Toggle("Connect history dots", isOn: $options.connected)
            Menu("Aircraft labels") {
              Toggle("Callsign", isOn: $options.callsign)
              Toggle("Altitude", isOn: $options.altitude)
              Toggle("Ground speed", isOn: $options.speed)
              Toggle("Climb / descent", isOn: $options.trend)
            }
          }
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
      Chart(plot: plot, size: chartSize, options: $options)
        .onGeometryChange(for: CGSize.self) { $0.size } action: { chartSize = $0 }
      Text("North up   \(plot.center)").font(.caption)
      if plot.air { Text("Altitude in hundreds of feet, + climb, − descent, speed in knots").font(.caption) }
      if let target = plot.rows.first(where: { $0.id == options.selected }) {
        HStack {
          Text(target.detail).font(.callout.monospacedDigit())
          Toggle("Follow", isOn: $options.follow).fixedSize()
          if options.watch.contains(target.id) {
            Button("Stop watching ID") { options.watch.removeAll { $0 == target.id } }
          } else {
            Button("Watch ID") { options.watch.append(target.id) }.disabled(options.watch.count >= 64)
          }
        }
        if plot.air {
          HStack {
            FlightHistory(points: plot.altitudes, unit: "ft")
            FlightHistory(points: plot.levels, unit: "dBFS")
          }
        }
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
      if plot.air {
        HStack {
          Text("Altitude (ft)")
          TextField("Minimum", text: $options.lower)
          TextField("Maximum", text: $options.upper)
          Button("Clear limits") { options.lower = ""; options.upper = "" }
        }.textFieldStyle(.roundedBorder)
      }
      if plot.air {
        DisclosureGroup("Aircraft filters") {
          Picker("Group", selection: $options.phase) {
            Text("All").tag(0)
            Text("Airborne").tag(1)
            Text("Ground").tag(2)
          }.pickerStyle(.segmented)
          HStack {
            TextField("Category", text: $options.category)
            TextField("Within NM of receiver", text: $options.within)
            Toggle("Watched only", isOn: $options.watched_only).fixedSize()
          }.textFieldStyle(.roundedBorder)
        }
      }
      DisclosureGroup("Watchlist (\(options.watch.count))") {
        HStack {
          TextField("Callsign or ID", text: $watchID).textFieldStyle(.roundedBorder)
          Button("Add") {
            let id = watchID.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
            if (1...32).contains(id.count) && !options.watch.contains(id) {
              options.watch.append(id)
              watchID = ""
            }
          }.disabled(options.watch.count >= 64)
          Menu("Remove") {
            ForEach(options.watch, id: \.self) { id in
              Button(id) { options.watch.removeAll { $0 == id } }
            }
          }.disabled(options.watch.isEmpty)
        }
      }
      List(plot.rows) { t in
        Button {
          options.selected = t.id
          if let p = t.point, plot.spacing > 0, TrafficOptions.rings.indices.contains(options.ring) {
            let scale = TrafficOptions.rings[options.ring] / plot.spacing
            options.pan = [(plot.origin[0]-p[0])*scale, (plot.origin[1]-p[1])*scale]
            tab = 0
          }
        } label: {
          if t.watched { Image(systemName: "star.fill").foregroundStyle(.pink) }
          Text(t.detail).monospacedDigit()
        }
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
      if plot.air {
        Section("Airports and runways") {
          Text("One per line. Enter a name, latitude and longitude separated by spaces. Add a second pair for the other runway end.")
            .font(.caption)
          TextField("FIELD 40.12 -90.34", text: $options.runways, axis: .vertical)
            .lineLimit(2...5).autocorrectionDisabled()
            .onChange(of: options.runways) { if options.runways.count > 4096 { options.runways = String(options.runways.prefix(4096)) } }
        }
      }
      Section("Saved locations on this iPad") {
        HStack {
          TextField("Location name", text: $location)
          let name = location.trimmingCharacters(in: .whitespacesAndNewlines)
          Button("Save") {
            places[name] = [options.lat, options.lon]
            location = ""
          }.disabled(!plot.receiver || !(1...48).contains(name.count) || places.count >= 32 || places[name] != nil)
        }
        ForEach(places.keys.sorted(), id: \.self) { key in
          HStack {
            Button(key) {
              if let pair = places[key], pair.count == 2 {
                options.lat = pair[0]
                options.lon = pair[1]
                options.follow = false
              }
            }
            Spacer()
            Button("Remove", role: .destructive) { places[key] = nil }
          }.buttonStyle(.borderless)
        }
      }
      if plot.receiver {
        Section("Farthest reception by direction") {
          Toggle("Show maximum range arcs on map", isOn: $options.coverage)
          ForEach(sectors.indices, id: \.self) { i in
            let suffix = plot.typical[i].map { String(format: "  median %.1f", $0) } ?? ""
            LabeledContent(sectors[i], value: String(format: "%.1f NM", plot.range[i]) + suffix)
          }
          Button("Save range CSV") { export(true, range: true) }
          if !note.isEmpty { Text(note).font(.caption) }
          Button("Reset range") { _ = options.data(4) }
        }
      }
    }
  }
  private func export(_ csv: Bool, range: Bool = false) {
    var v = options
    v.query = search
    let name = (range ? "Range_" : "Reports_") + "\(Int(Date().timeIntervalSince1970 * 1000))." + (csv ? "csv" : "json")
    do {
      guard let bytes = v.data(range ? 8 : csv ? 3 : 2) else { throw CocoaError(.fileWriteUnknown) }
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
            HStack {
              Text(rows[i].utc).font(.caption)
              if rx.canReplay(rows[i].stamp) {
                Button("Replay audio") { if sdr_report(rows[i].stamp) { dismiss() } }.buttonStyle(.borderless)
              }
            }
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
        let bins: [String:[Int]] = TrafficOptions().read(9, Double(minutes)) ?? [:]
        Text("Oldest first. Green is active, gray is quiet and gaps are unobserved.").font(.caption)
        List(rows.indices, id: \.self) { i in
          LabeledContent(String(format: "%.6f MHz", rows[i][0]/1e6),
                         value: String(format: "%.1f%%", rows[i][1])).monospacedDigit()
          if let cells = bins[String(Int(rows[i][0]))] {
            Canvas { g, size in
              let w = size.width / 30
              for (n, cell) in cells.enumerated() where cell > 0 {
                let box = CGRect(x: CGFloat(n)*w, y: 0, width: max(1,w-1), height: size.height)
                g.fill(Path(box), with: .color(cell == 2 ? .green : .gray))
              }
            }.frame(height: 8)
          }
        }
      }.navigationTitle("Scan occupancy")
        .toolbar { Button("Done") { dismiss() } }
    }
  }
}
