"""Parse the pinned rustc textual MIR export. Fail on incomplete coverage, unrecognised
terminators, missing gates, missing targets or changed enum shapes. No network."""

import json
import re
import sys
from pathlib import Path

if not __debug__:
    raise RuntimeError(
        "Run without Python optimization so extraction checks are enabled"
    )

base = Path(__file__).resolve().parents[1]
repo = Path(sys.argv[1]).resolve()
logs, dst = base / "logs", base / "Radio"


def parse(text):
    matches = list(
        re.finditer(
            r"^    bb(\d+)( \(cleanup\))?: \{\n(.*?)\n    \}", text, re.M | re.S
        )
    )
    assert len(matches) == len(re.findall(r"^    bb\d+", text, re.M)) > 0
    blocks = []
    for index, m in enumerate(matches):
        assert int(m[1]) == index
        term = m[3].splitlines()[-1].strip()
        normal, unwind = [], []
        if term not in (
            "return;",
            "unreachable;",
            "resume;",
            "terminate(abi);",
            "terminate(cleanup);",
        ):
            assert " -> " in term, term
            part = term.rsplit(" -> ", 1)[1]
            assert re.fullmatch(
                r"(?:\[.+\]|bb\d+|unwind (?:continue|unreachable|terminate\(cleanup\)|bb\d+));",
                part,
            ), part
            for e in re.finditer(r"(unwind: |unwind )?\bbb(\d+)\b", part):
                (unwind if e[1] else normal).append(int(e[2]))
            # A diverging panic call can only unwind. rustc prints its single
            # target without the "unwind:" label used by two-successor calls.
            if part.startswith("bb") and not term.startswith("goto -> "):
                assert re.match(
                    r"_\d+ = (core::panicking::(panic|assert_failed)|std::rt::panic_fmt|panic\(const )",
                    term,
                ), term
                unwind, normal = normal, []
            assert len(normal) + len(unwind) == part.count("bb"), part
            assert normal or unwind or "unwind" in part, term
        blocks.append(
            (bool(m[2]), term == "return;", tuple(normal), tuple(unwind), m[3])
        )
    return blocks


def bodies(name):
    s = (logs / (name + ".mir")).read_text()
    # Use single-line headers so constants, promoted values and CTFE copies
    # cannot swallow a subsequent function definition.
    items = list(re.finditer(r"^([^ \n/][^\n]* \{)\n(.*?)^\}[ \t]*$", s, re.S | re.M))
    total = 0
    for item in items:
        if not re.search(r"^    bb\d+", item[2], re.M):
            continue
        bs = parse(item[2])
        total += len(bs)
        yield item[1], bs
    assert total == len(re.findall(r"^    bb\d+", s, re.M)), (name, total)
    assert total and "fn " in s


def lean(x):
    if type(x) is bool:
        return str(x).lower()
    return str(list(x)).replace(" ", "")


def row(b):
    return "⟨" + ",".join(map(lean, b[:4])) + "⟩"


def graph(bs):
    return "[" + ",\n ".join(row(b) for b in bs) + "]"


def header():
    return """import Radio.Flow
namespace Radio.Extracted
open Radio.Flow
set_option maxRecDepth 12000
set_option maxHeartbeats 12000000
"""


def cert(name, ty, contents, check):
    return f"def {name} : {ty} := {contents}\ntheorem {name}_checked : {check} {name} = true := by decide +kernel\n"


allMir = {}
graphs = {}
inventory = ["profile\tid\tblocks\tedges\tlocal unwind targets\tdefinition"]
profiles = [
    "desktop",
    "default",
    "android",
    "core",
    "cli",
    "headless",
    "dsp",
    "io",
    "unit",
    "desktop_driver",
    "usb_driver",
]
stats = {}
for profile in profiles:
    items = allMir[profile] = list(bodies(profile))
    stats[profile] = [len(items), sum(len(bs) for _, bs in items)]
    for title, bs in items:
        sig = tuple(b[:4] for b in bs)
        key = graphs.setdefault(sig, len(graphs))
        inventory.append(
            f"{profile}\tcfg{key}\t{len(bs)}\t{sum(len(b[2]+b[3]) for b in bs)}\t{sum(len(b[3]) for b in bs)}\t{title[:-2]}"
        )
print(stats, len(graphs), "unique graphs", sum(map(len, graphs)), "unique blocks")
(base / "inventory.tsv").write_text("\n".join(inventory) + "\n")
out = header()
for sig, k in graphs.items():
    out += cert("cfg" + str(k), "Graph", graph(sig), "valid")
(dst / "Graphs.lean").write_text(out + "end Radio.Extracted\n")
checks = [
    (
        "fftReadyBeforeSearch", "desktop", r"^fn (?:engine::)?run\(",
        r"Spectrum::ready\(", r"Scanner::search\(",
    ),
    (
        "passbandBeforeSkipping", "desktop", r"^fn scan::.*::search\(",
        r" = usable_offset\(", r"ScanRange::next\(",
    ),
    (
        "validateBeforeListExport", "desktop", r"^fn bookmarks::.*::file\(",
        r"Library::export\(", r"File::create_new::",
    ),
    (
        "limitBeforeListImport", "desktop", r"^fn bookmarks::.*::file\(",
        r" as std::io::Read>::take\(", r"Library::import\(",
    ),
    (
        "tcpBlockBeforeEnqueue", "desktop", r"^fn stream::.*::send\(_1: &mut stream::Sink,",
        r"Vec::<u8>::is_empty\(", r"SyncSender::.*::try_send\(",
    ),
    (
        "encodeBeforeAction", "desktop", r"^fn protocol::.*::action\(",
        r"Action::encode\(", r" = protocol::command::",
    ),
    (
        "packetBeforeDecompression", "desktop", r"^fn protocol::.*::next_block\(",
        r" = receive::<TcpStream>\(", r"Decompressor::.*::decompress\(",
    ),
    (
        "limitBeforeWidget", "desktop", r"^fn remote::parse\(",
        r" = Lt\(.*const remote::MAX_CONTROLS\)", r"Vec::<remote::Widget>::push\(",
    ),
    (
        "gainBeforeWav", "desktop", r"^fn sink::.*::configure\(_1: &mut Recorders,",
        r"RangeInclusive::<f32>::contains::<f32>", r" = wav\(",
    ),
    (
        "scanValidation",
        "desktop",
        r"^fn scan::.*::new\(_1: ScanRange,",
        r"ScanRange::validate\(",
        r" = Scanner \{",
    ),
    (
        "levelBeforeScan",
        "desktop",
        r"^fn (?:engine::)?run\(",
        r"Channel::level\(",
        r"Scanner::observe\(",
    ),
    (
        "capacityBeforeEncoding",
        "desktop",
        r"^fn sink::.*::write\(_1: &mut Recorders,",
        r"sink::capacity\(",
        r"Encoding::write\(",
    ),
    (
        "androidLiveConfig",
        "android",
        r"^fn rtl::.*::configure_rtl\(",
        r"DeviceBuilder::config\(",
        r"Device::configure\(",
    ),
    (
        "desktopLiveConfig",
        "desktop",
        r"^fn rtl::.*::configure_rtl\(",
        r"DeviceBuilder::config\(",
        r"Device::configure\(",
    ),
    (
        "silenceBeforePlayback",
        "android",
        r"^fn audio::.*::render\(_1: &mut Playback,",
        r"::fill\(.*::EQUILIBRIUM\)",
        r"Consumer>::try_pop\(",
    ),
    (
        "recordBeforePlayback",
        "android",
        r"^fn (?:engine::)?run\(",
        r"Recorders::write\(",
        r"Speaker::write\(",
    ),
    (
        "replyBeforeOwnership",
        "android",
        r"^fn bridge::.*::step\(",
        r"::and_then::.*android_usb::decode",
        r" as FromRawFd>::from_raw_fd\(",
    ),
    (
        "usbRateBeforeOpen",
        "android",
        r"^fn (?:engine::)?run\(",
        r" = validate_rate\(",
        r" = open\(",
    ),
    (
        "usbOpenBeforeStream",
        "android",
        r"^fn open\(_1: &source::SourceConfig, _2: OwnedFd\)",
        r"DeviceBuilder::open_fd\(",
        r"Device::rx_stream\(|RxStream::start\(",
    ),
    (
        "usbClaimBeforeStart",
        "android",
        r"^fn open\(_1: &source::SourceConfig, _2: OwnedFd\)",
        r"Device::rx_stream\(",
        r"RxStream::start\(",
    ),
    (
        "usbReadBeforePeriodCheck",
        "android",
        r"^fn rtl::.*::read\(_1: &mut rtl::Rtl,",
        r"RxStream::read\(",
        r" = repeating_buffer\(",
    ),
    (
        "usbPeriodCheckBeforeSuccess",
        "android",
        r"^fn rtl::.*::read\(_1: &mut rtl::Rtl,",
        r" = repeating_buffer\(",
        r"_0 = std::result::Result::<usize, anyhow::Error>::Ok\(",
    ),
    (
        "usbIdentityBeforeDescriptor",
        "usb_driver",
        r"^fn usb::.*::open_fd::\{closure#1\}\(",
        r"Selector::matches_id\(",
        r" = discovery::DeviceDescriptor \{",
    ),
    (
        "androidLaunch",
        "android",
        r"^fn android_main\(",
        r"AndroidApp::external_data_path\(",
        r" = launch\(",
    ),
    (
        "saveBeforeStart",
        "desktop",
        r"^fn gui::.*::start\(",
        r"Radio::store\(",
        r"Session::start\(",
    ),
    (
        "indexBeforeTune",
        "desktop",
        r"^fn engine::select_frequency\(",
        r"::get_mut::",
        r"\(\(\*_\d+\)\.0: (?:i32|u64)\) = ",
    ),
    (
        "runValid",
        "desktop",
        r"^fn (?:engine::)?run\(",
        r"Settings::validate\(",
        r"(SourceConfig::open|Rig::bind|UdpSink::open|Spectrum::new|Channel::with_phase|Recorders::write)\(",
    ),
    (
        "receiveLimit",
        "desktop",
        r"^fn receive\(",
        r"RangeInclusive.*::contains::",
        r"::resize\(",
    ),
    ("spyLimit", "desktop", r"^fn message\(", r" = Le\(", r"::resize\("),
    (
        "stopBeforeJoin",
        "desktop",
        r"::drop\(_1: &mut Session\)",
        r"::send\(",
        r"::join\(",
    ),
    (
        "writerCreation",
        "desktop",
        r"^fn wav\(",
        r"File::create_new::",
        r"WavWriter.*::new\(",
    ),
    (
        "persistOrder",
        "desktop",
        r"::store::\{closure#0\}\(",
        r"std::fs::write::",
        r" = rename::",
    ),
    (
        "cliParse",
        "cli",
        r"^fn main\(",
        r"Parser>::parse\(",
        r" = (Session::start|serve)\(",
    ),
    (
        "spyRate",
        "desktop",
        r"^fn spyserver::.*::open\(",
        r"validate_rate\(",
        r" = setting\(",
    ),
    (
        "serverRate",
        "desktop",
        r"^fn protocol::.*::open\(",
        r"parse_rate\(",
        r" = protocol::command::",
    ),
    (
        "samplesBeforeOutput",
        "desktop",
        r"^fn (?:engine::)?run\(",
        r" as source::Source>::read\(",
        r"(Recorders::write|Speaker::write|UdpSink::audio|UdpSink::iq)\(",
    ),
    (
        "firstRead",
        "desktop",
        r"^fn (?:engine::)?run\(",
        r" = Spectrum::new\(",
        r" as source::Source>::read\(",
    ),
]
out = header()
audit = []
for name, profile, fn, match, protected in checks:
    matched = [x for x in allMir[profile] if re.search(fn, x[0])]
    assert len(matched) == 1, (name, profile, fn, len(matched))
    [(title, bs)] = matched
    gates = {i for i, b in enumerate(bs) if re.search(match, b[4])}
    ops = {i for i, b in enumerate(bs) if re.search(protected, b[4])}
    assert gates and ops and not gates & ops, (name, gates, ops)

    def reach(stop):
        seen = set()
        todo = [0]
        while todo:
            p = todo.pop()
            if p in seen:
                continue
            seen.add(p)
            if p not in stop:
                todo.extend(bs[p][2] + bs[p][3])
        return seen

    before = reach(gates)
    assert ops <= reach(set()) and not ops & before, (name, ops & before)
    sites = [(i in gates, i in ops, i in before, b[2] + b[3]) for i, b in enumerate(bs)]
    out += cert(name, "Sites", graph(sites), "guarded")
    audit.append((name, profile, title, sorted(gates), sorted(ops)))
(dst / "Guards.lean").write_text(out + "end Radio.Extracted\n")
(base / "guard-sites.json").write_text(json.dumps(audit, indent=2) + "\n")


def variants(source, name):
    data = (repo / "src" / source).read_text()
    body = re.search("pub enum " + name + r" \{([^}]+)\}", data)[1]
    fields = [i.strip() for i in body.split(",") if i.strip()]
    assert all(re.fullmatch(r"[A-Za-z0-9]+", v) for v in fields)
    return fields


def lookup(profile, method, names):
    """Evaluate only MIR functions matching this switch/constant/goto/return grammar."""
    [(title, bs)] = [
        x for x in allMir[profile] if re.search("(?:^fn |::)" + method + r"\(", x[0])
    ]
    m = re.fullmatch(
        r"_2 = discriminant\((?:_1|\(\(\*_1\)\.0: source::Input\))\);\s+switchInt\(move _2\) -> \[(.*)\];",
        bs[0][4].strip(),
    )
    assert m, title
    cases = dict(pair.split(": bb") for pair in m[1].split(", "))
    assert set(cases) <= set(map(str, range(len(names)))) | {"otherwise"}
    values = []
    for i in range(len(names)):
        body = bs[int(cases.get(str(i), cases["otherwise"]))][4].strip()
        m = re.fullmatch(
            r"_0 = const (true|false|[0-9]+)(?:_usize|_u32|_u16)?;\s+goto -> bb(\d+);", body
        )
        assert m and bs[int(m[2])][4].strip() == "return;", body
        values.append(m[1])
    return values


out = "import Std\nnamespace Radio.Tables\n"
for enumName, filename, methods in [
    ("Mode", "dsp.rs", ["bandwidth"]),
    ("Encoding", "source.rs", ["width"]),
    ("WavEncoding", "sink.rs", ["bits"]),
    ("Input", "source.rs", ["paced", "tunable"]),
]:
    names = variants(filename, {"Encoding": "Format", "WavEncoding": "Encoding"}.get(enumName, enumName))
    out += (
        "inductive "
        + enumName
        + " where\n  | "
        + " | ".join(names)
        + "\n  deriving DecidableEq\n"
    )
    for method in methods:
        vals = lookup("desktop", method, names)
        for prof in ["default", "core", "android", "unit"]:
            assert lookup(prof, method, names) == vals
        ty = "Bool" if vals[0] in ("true", "false") else "Nat"
        out += "def " + method + " : " + enumName + " → " + ty + "\n"
        for name, value in zip(names, vals):
            out += f"  | .{name} => {value}\n"
gui = (repo / "src/gui/assets.rs").read_text()
paths = [repo / "src/gui" / s for s in re.findall(r'include_str!\("(.+?)"\)', gui)]
plans = [json.loads(f.read_text()) for f in paths if "bandplans" in f.parts]
palettes = [json.loads(f.read_text()) for f in paths if "colormaps" in f.parts]
assert len(plans) + len(palettes) == len(paths)
assert all(re.fullmatch("#[0-9a-fA-F]{6}", c) for pal in palettes for c in pal["map"])
assert all(
    isinstance(b["name"], str)
    and isinstance(b["start"], (int, float))
    and isinstance(b["end"], (int, float))
    for plan in plans
    for b in plan["bands"]
)
out += f"def planCount : Nat := {len(plans)}\n"
out += "def stops : List Nat := " + lean([len(pal["map"]) for pal in palettes]) + "\n"
for var, path in [
    ("W", "gui/scope.rs"),
    ("H", "gui/scope.rs"),
    ("AUDIO_RATE", "dsp.rs"),
    ("MAX_VFOS", "engine.rs"),
    ("MAX_FFT", "engine.rs"),
    ("RDS_TIMEOUT", "rds.rs"),
    ("GROUP_GUARD", "rds.rs"),
    ("MAX_PACKET", "protocol.rs"),
    ("MAX_ACTION", "remote.rs"),
    ("MAX_CONTROLS", "remote.rs"),
    ("TCP_QUEUE", "stream.rs"),
    ("PERIOD", "source.rs"),
    ("BLANK_LIMIT", "filters.rs"),
    ("IF_WEIGHT", "filters.rs"),
    ("DECIMATION", "filters.rs"),
    ("IF_HZ", "../vendor/rtlsdr-nusb-android/src/tuners/mod.rs"),
    ("XTAL_HZ", "../vendor/rtlsdr-nusb-android/src/tuners/mod.rs"),
    ("LO_SHIFT", "../vendor/rtlsdr-nusb-android/src/rtl2832u.rs"),
]:
    raw = (repo / "src" / path).read_text()
    val = re.search("const " + var + r": (?:usize|u32|u64|u8) = ([0-9_]+);", raw)[1]
    out += f"def {var} : Nat := {int(val)}\n"
tones = re.search(r"pub const TONES: \[u16; (\d+)\] = \[([0-9,\s]+)\];",
                  (repo / "src/filters.rs").read_text())
values = [int(n) for n in tones[2].strip().rstrip(",").split(",")]
assert len(values) == int(tones[1])
out += f"def tones : List Nat := {values}\n"
rates = re.search(r"pub const RATES: \[u32; (\d+)\] = \[([0-9_,\s]+)\];",
                 (repo / "src/remote.rs").read_text())
rate_values = [int(n) for n in rates[2].strip().rstrip(",").split(",")]
assert len(rate_values) == int(rates[1])
out += f"def serverRates : List Nat := {rate_values}\n"
gain = re.search(r"pub const GAIN_STEPS: \[u16; (\d+)\] = \[([0-9,\s]+)\];",
                 (repo / "src/source.rs").read_text())
steps = [int(n) for n in gain[2].strip().rstrip(",").split(",")]
assert len(steps) == int(gain[1])
out += f"def gainSteps : List Nat := {steps}\n"
modes = re.search(r"const MODES: \[Mode; (\d+)\] = \[([^]]+)\];",
                  (repo / "src/gui/bookmarks.rs").read_text())
wire = re.findall(r"Mode::(\w+)", modes[2])
assert len(wire) == int(modes[1])
out += "def bookmarkModes : List Mode := [" + ", ".join("." + m for m in wire) + "]\n"
bridge = (repo / "android/app/src/main/java/io/github/juanaroig/sdrpprust/UsbActivity.java").read_text()
statuses = re.findall(r"\b([A-Z_]+) = (-\d+)", bridge)
assert [k for k, _ in statuses] == [
    "WAIT", "NO_HOST", "NO_DEVICE", "DENIED", "DETACHED", "OPEN_FAILED"
]
for key, val in statuses:
    out += f"def USB_{key} : Int := {int(val)}\n"
[vendor] = re.findall(r"device\.getVendorId\(\) == (0x[0-9a-f]+)", bridge)
products = re.findall(r"device\.getProductId\(\) == (0x[0-9a-f]+)", bridge)
out += f"def usbVendor : Nat := {vendor}\n"
out += "def usbProducts : List Nat := [" + ", ".join(products) + "]\n"
(dst / "Tables.lean").write_text(out + "end Radio.Tables\n")
