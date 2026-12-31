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
                    r"_\d+ = (core::panicking::(panic|assert_failed)|std::rt::panic_fmt|std::rt::panic_display::<|panic\(const )",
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
    return """import Radio.Index
namespace Radio.Extracted
open Radio.Flow
set_option maxRecDepth 32768
set_option maxHeartbeats 12000000
"""


def cert(name, ty, rows, check):
    # Lean verifies the index against the full list before using it.
    theorem, column = ("graphIndex", 0) if ty == "Graph" else ("siteIndex", 2)
    bits = sum(1 << i for i, row in enumerate(rows) if row[column])
    return (
        f"def {name} : {ty} := {graph(rows)}\n"
        f"theorem {name}_checked : {check} {name} = true :=\n"
        f"  {theorem} {name} {len(rows)} {bits} (by decide +kernel)\n"
    )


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
    "fidelity",
    "io",
    "plugin",
    "audio_plugin",
    "receiver_plugin",
    "unit",
    "dab_helper",
    "desktop_driver",
    "usb_driver",
    "ipad",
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
    out += cert("cfg" + str(k), "Graph", sig, "valid")
(dst / "Graphs.lean").write_text(out + "end Radio.Extracted\n")
checks = [
    ("normalizeSymbolPairs", "desktop", r"^fn (?:gui::pictures::)?normalize_meteor\(",
     r" = Rem\(.*const 2_u64", r"File::create_new::<"),
]
for profile in ("desktop", "android"):
    for name, fn, gate, op in [
        ("SigmfRate", r"archive::load\(", r"validate_rate\(", r" = (?:source::)?Input::Raw;"),
        ("SigmfWidth", r"archive::load\(", r"Format::width\(", r" = (?:source::)?Input::Raw;"),
        ("ClipSelection", r"(?:archive::)?trim\(", r" = (?:archive::)?selection\(", r"File::create_new::<"),
        ("RewindLimit", r"monitor::.*::feed\(_1: &mut (?:monitor::)?Shift,", r"clamp_delay\(", r"Index<usize>>::index\("),
        ("ScanAttribution", r"(?:gui::)?tools::.*::tools_tick\(", r"current_sample\(", r"::push_front\("),
        ("BookmarkAttribution", r"(?:gui::)?tools::.*::tools_tick\(", r"current_sample\(", r"Bookmark>::push\("),
        ("TriggerFilename", r"(?:monitor::)?trigger_label\(", r"Path::file_name\(", r"OsStr::to_string_lossy\("),
        ("PortableValidation", r"(?:gui::)?tools::.*::apply\(_1: (?:tools::)?Portable,", r"Settings::validate\(", r"Library::migrate\("),
    ]:
        checks.append((profile + name, profile, "^fn " + fn, gate, op))
for profile in ("desktop", "android"):
    for control in ("rate", "offset"):
        checks.append((
            profile + control.title() + "OnCommit", profile,
            rf"^fn (?:gui::controls::)?{control}_control\(",
            r"::update_while_editing\(.*const false\)", r"Ui::add::<.*DragValue",
        ))
    checks.append((
        profile + "CaptureBeforeMix", profile,
        r"^fn dsp::.*::process\(_1: &mut (?:dsp::)?Channel,",
        r"Vfo::in_capture\(", r"Osc::tick\(",
    ))
checks += [
    ("usbFamilyBeforeDriver", "android", r"^fn usb\(",
     r" = family\(", r" = callback::open\("),
    ("usbRateBeforeVendor", "android", r"^fn (?:engine::)?open_input\(",
     r" = validate_rate\(", r" = usb\("),
    ("usbFdBeforeTune", "android", r"^fn callback::open\(",
     r" as AsRawFd>::as_raw_fd\(", r" as source::Source>::tune\("),

    ("metisLength", "desktop", r"^fn network::metis\(",
     r" = Eq\(.*const 1032_usize", r"::as_chunks::<512>"),
    ("rfspaceLength", "desktop", r"^fn rfspace\(",
     r" = Ge\(.*const 8_usize", r"::as_chunks::<4>"),
    ("spectranLength", "desktop", r"^fn chunk\(",
     r"RangeInclusive::<usize>::contains", r"::read_exact\("),
    ("modeSaveBeforeRecall", "desktop", r"^fn dsp::.*::set_mode\(",
     r"ModeSettings::capture\(", r"ModeSettings::apply\("),
    ("portRate", "desktop", r"^fn playback::.*::open\(",
     r"AudioRate::new\(", r"libloading::Library::get::"),
    ("udpLimit", "desktop", r"^fn sink::.*::send\(_1: &UdpSink,",
     r"RangeInclusive::<usize>::contains", r"UdpSocket::send\("),
    ("remoteSourceIndex", "desktop", r"^fn remote::.*::apply\(_1: &mut Server,",
     r"SourceConfig\]>::get::<usize>", r"SourceConfig as Clone>::clone\("),
    ("companionBeforeSpawn", "desktop", r"^fn host::<impl .*::open\(",
     r"stream::Sink::open\(", r"Command::spawn\("),
    ("meteorCorrection", "desktop", r"^fn decoder::.*::push\(_1: &mut Meteor,",
     r"Meteor::correct\(", r"::extend::<\[u8; 2\]>"),
    ("vendorContext", "desktop", r"^fn receivers::open\(",
     r"CString::new::", r"libloading::Library::get::"),
    ("validateCompanionModules", "desktop", r"^fn (?:engine::)?run\(",
     r"Settings::validate\(", r"Companion::open\("),

    ("rspVersionBeforeEnumeration", "desktop", r"^fn sdrplay::open\(",
     r" = sdrplay::compatible\(", r' = const "sdrplay_api_GetDevices";'),
    ("vendorLibraryFile", "desktop", r"^fn native::load\(",
     r"Path::is_file\(", r"libloading::Library::new::"),
    ("moduleBeforeHost", "desktop", r"^fn host::open\(",
     r"Path::is_file\(", r"Command::spawn\("),
    ("installPath", "desktop", r"^fn install\(",
     r" = validate_path\(", r"File::create_new::"),
    ("pluginPath", "desktop", r"^fn plugins::.*::load\(",
     r" = validate_path\(", r"libloading::Library::new::"),
    ("filterBeforeDemod", "desktop", r"^fn (?:engine::)?run\(",
     r"Chain::process\(", r"(Spectrum::feed|Channel::process)\("),
    ("decoderVfo", "desktop", r"^fn decoder::.*::new\(_1: &options::Options",
     r"::get::<usize>", r"Decoder::setup\("),
    ("decoderFilter", "desktop", r"^fn decoder::.*::process\(",
     r"Tap::process\(", r"(Speech|Meteor|Pager|Video)::push\("),
    ("voiceHeader", "desktop", r"^fn decoder::.*::link\(",
     r"LsfFrame::check_crc\(", r"LsfFrame::encryption_type\("),
    ("segmentBeforeVoice", "desktop", r"^fn decoder::.*::stream\(",
     r"LichCollection::set_segment\(", r"Codec2::decode\("),
    ("rateBeforeDecimation", "desktop", r"^fn frontend::.*::new\(",
     r" = effective_rate\(", r"Tap::new\("),
    ("offsetBeforeRetune", "desktop", r"^fn frontend::.*::tune\(",
     r" = hardware_hz\(", r" as source::Source>::tune\("),
    ("exportSelection", "desktop", r"^fn (?:engine::)?run\(",
     r"Vfo\]>::get::<usize>", r"Tap::new\("),
    ("profileLimit", "desktop", r"^fn gui::profile::read\(",
     r" as std::io::Read>::take\(", r"from_slice::"),
    ("validateExtras", "desktop", r"^fn (?:engine::)?run\(",
     r"Settings::validate\(", r"(Chain::open|Presence::new|Follower::new|Front::new)\("),
    ("recordBeforePortAudio", "desktop", r"^fn (?:engine::)?run\(",
     r"Recorders::write\(", r"Port::write\("),
    (
        "fftReadyBeforeSearch", "desktop", r"^fn (?:engine::)?run\(",
        r"Spectrum::ready\(", r"Scanner::search\(",
    ),
    (
        "passbandBeforeSkipping", "desktop", r"^fn scan::.*::search\(",
        r"Vfo::dial_limits\(", r"ScanRange::next\(",
    ),
    (
        "validateBeforeListExport", "desktop", r"^fn (?:gui::)?bookmarks::.*::file\(",
        r"Library::export\(", r"File::create_new::",
    ),
    (
        "limitBeforeListImport", "desktop", r"^fn (?:gui::)?bookmarks::.*::file\(",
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
        r"^fn scan::.*::new\(_1: (?:scan::)?ScanRange,",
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
        "historyBeforePreview",
        "desktop",
        r"^fn (?:replay::)?history_block\(",
        r" = (?:replay::)?history_skip\(",
        r"::resize\(",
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
        r"^fn (?:android_usb::)?bridge::.*::step\(_1: &mut Access,",
        r"::and_then::.*android_usb::decode",
        r" as FromRawFd>::from_raw_fd\(",
    ),
    (
        "usbRateBeforeOpen",
        "android",
        r"^fn (?:engine::)?open_input\(",
        r" = validate_rate\(",
        r" = rtl::open\(",
    ),
    (
        "usbOpenBeforeStream",
        "android",
        r"^fn rtl::open\(_1: &source::SourceConfig, _2: OwnedFd\)",
        r"DeviceBuilder::open_fd\(",
        r"Device::rx_stream\(|RxStream::start\(",
    ),
    (
        "usbClaimBeforeStart",
        "android",
        r"^fn rtl::open\(_1: &source::SourceConfig, _2: OwnedFd\)",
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
        "usbRetireBeforeReset", "android", r"^fn rtl::.*::restart\(_1: &mut rtl::Rtl",
        r"RxStream::close\(", r"Device::configure\(",
    ),
    (
        "usbResetBeforeReclaim", "android", r"^fn rtl::.*::restart\(_1: &mut rtl::Rtl",
        r"Device::configure\(", r"Device::rx_stream\(",
    ),
    (
        "usbReclaimBeforeRestart", "android", r"^fn rtl::.*::restart\(_1: &mut rtl::Rtl",
        r"Device::rx_stream\(", r"RxStream::start\(",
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
        r" = gui::launch\(",
    ),
    (
        "saveBeforeStart",
        "desktop",
        r"^fn gui::.*::start\(",
        r"Radio::store\(",
        r"Session::with_listener\(",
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
        r" = (?:std::fs::)?rename::",
    ),
    (
        "cliParse",
        "cli",
        r"^fn main\(",
        r"Parser>::parse\(",
        r" = (Session::start|serve_list)\(",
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
        r"Front::read_observed::<",
        r"(Recorders::write|Speaker::write|UdpSink::send)\(",
    ),
    (
        "firstRead",
        "desktop",
        r"^fn (?:engine::)?run\(",
        r" = Spectrum::new\(",
        r"Front::read_observed::<",
    ),
]
for profile in ("desktop", "android", "ipad"):
    checks += [
        (profile + "ReadBeforeObservation", profile, r"^fn frontend::.*::read_observed\(",
         r" as source::Source>::read\(", r"::call_mut\("),
        (profile + "ObserveBeforeDecimation", profile, r"^fn frontend::.*::read_observed\(",
         r"::call_mut\(", r"Tap::process\("),
    ]
for profile in ("desktop", "android"):
    checks += [
        (profile + "RouteBounds", profile, r"^fn stream::.*::open\(_1: &stream::Route,",
         r"Route::validate\(", r"SubWithOverflow\(|(?:UdpSink|stream::Sink)::open\("),
        (profile + "AudioBeforeRoute", profile, r"^fn (?:engine::)?run\(",
         r"Chain::audio\(", r"ChannelOutput::send\("),
        (profile + "PlutoContext", profile, r"^fn (?:native::)?pluto::open\(",
         r"RangeInclusive::<usize>::contains", r"::read_exact\("),
        (profile + "PlutoDevices", profile, r"^fn (?:native::)?pluto::open\(",
         r"::read_exact\(", r" = (?:pluto::)?devices\("),
        (profile + "PlutoSize", profile, r"^fn (?:native::)?pluto::.*::refill\(",
         r" = Le\(", r"::is_multiple_of\("),
        (profile + "PlutoFrame", profile, r"^fn (?:native::)?pluto::.*::refill\(",
         r"::is_multiple_of\(.*const 4_usize", r"::read_exact\("),
        (profile + "BookmarkName", profile, r"^fn gui::profile::load\(",
         r'Path::join.*"frequency_manager_config\.json"', r"Path::try_exists\("),
        (profile + "BookmarkFallback", profile, r"^fn gui::profile::load\(",
         r"Path::try_exists\(", r'= const "frequency_manager\.json"'),
    ]
checks += [
    ("nativePairCount", "desktop", r"^fn additional::.*::read\(",
     r"RangeInclusive::<i32>::contains", r"::as_chunks::<2>"),
    ("panelBounds", "desktop", r"^fn native::panel::.*::set\(",
     r"RangeInclusive::<i32>::contains", r" = Rem\("),
    ("panelStep", "desktop", r"^fn native::panel::.*::set\(",
     r" = Rem\(", r" = move _\d+\(copy _2, copy _3\)"),
    ("serverPanel", "desktop", r"^fn remote::.*::apply\(_1: &mut Server,",
     r" = native::panel::controls\(", r"Knob::set\("),
    ("resourceLimit", "desktop", r"^fn gui::assets::read_dir\(",
     r"::take\(.*const 2097153_u64", r"::read_to_string\("),
    ("portableHost", "desktop", r"^fn run_core\(",
     r" = runtime\(", r"Library::open::"),
    ("channelPlugin", "desktop", r"^fn plugins::.*::audio\(_1: &mut plugins::Chain,",
     r"core::slice::<impl \[\[f32; 2\]\]>::as_(?:mut_)?ptr\(", r" = copy _\d+\(.*const dsp::AUDIO_RATE"),
    ("audioBeforeUdp", "desktop", r"^fn stream::.*::send\(_1: &mut ChannelOutput,",
     r"AudioRate::convert\(", r"UdpSink::send::<Copied"),
    ("iqBeforeUdp", "desktop", r"^fn stream::.*::send\(_1: &mut ChannelOutput,",
     r"Tap::process\(", r"UdpSink::send::<std::iter::Map"),
]
for profile in ("desktop", "android"):
    checks += [
        (profile + "AirMode", profile, r"^fn (?:gui::profile::)?import_source\(",
         r'= const "gainMode"', r'const "(sensitiveGain|lnaAgc|mixerAgc)"'),
        (profile + "LowIfIndex", profile, r"^fn source::.*::low_if\(",
         r"::checked_sub\(", r"::get::<usize>"),
        (profile + "RspIf", profile, r"^fn (?:native::)?sdrplay::open\(",
         r" = Le\(.*const 6_u8", r"Hardware::low_if\("),
        (profile + "RspAgc", profile, r"^fn (?:native::)?sdrplay::.*::configure_hardware\(",
         r"Agc::valid\(", r" = move _\d+\(move _\d+, move _\d+, move _\d+, move _\d+\)"),
        (profile + "ProfileRate", profile, r"^fn (?:gui::)?devices::.*::select\(_1: &mut Profiles,",
         r"validate_rate\(", r"\(\(\*_4\)\.3: u32\) ="),
        (profile + "AuxIndex", profile, r"^fn engine::.*::auxiliary\(",
         r"Vfo>::push\(", r"Vfo>::len\("),
        (profile + "LiveStream", profile, r"^fn stream::.*::change\(_1: &mut Streams,",
         r"Route::validate\(", r"SubWithOverflow\(|Builder::spawn::<|Conversion::new\("),
        (profile + "StreamCommit", profile, r"^fn stream::.*::poll::\{closure#\d+\}\(.*_2: ChannelOutput\)",
         r"ChannelOutput::tune\(", r"ChannelOutput>::insert\("),
        (profile + "RigRecorder", profile, r"^fn rig::.*::permissions\(",
         r"::checked_sub\(", r"::and_then::<&RecorderProfile"),
        (profile + "TcpGainIndex", profile, r"^fn (?:source::)?rtl_controls\(",
         r" = Le\(.*const 28_u8", r"rtl_cmd::.*const 13_u8"),
        (profile + "RecorderBusy", profile, r"^fn sink::.*::switch\(_1: &mut Recorders,",
         r"Recorders::active\(", r"Recorders::configure\("),
        (profile + "RecorderChannel", profile, r"^fn sink::.*::switch\(_1: &mut Recorders,",
         r"Option::<usize>::is_none_or", r"Recorders::configure\("),
        (profile + "MeteorFile", profile, r"^fn decoder::.*::control\(_1: &mut (?:decoder::)?Decoder,",
         r"Option::<File>::is_none\(", r"File::create_new::"),
        (profile + "LiveFormat", profile, r"^fn protocol::.*::transport\(_1: &mut (?:protocol::)?Client,",
         r"const (?:protocol::)?COMPRESSION,", r"const (?:protocol::)?TYPE,"),
        (profile + "BulkCopy", profile, r"^fn (?:gui::)?bookmarks::.*::bulk\(",
         r"HashSet.*::insert\(", r"Bookmark>::push\("),
    ]
checks += [
    ("bladeRateBeforeEnable", "desktop", r"^fn (?:native::)?synchronous::.*::blade\(",
     r' = const "bladerf_set_sample_rate"', r' = const "bladerf_enable_module"'),
    ("limeRateBeforeStream", "desktop", r"^fn (?:native::)?synchronous::.*::lime\(",
     r' = const "LMS_GetSampleRate"', r' = const "LMS_SetupStream"'),
    ("uhdRateBeforeStream", "desktop", r"^fn (?:native::)?synchronous::.*::usrp\(",
     r' = const "uhd_usrp_get_rx_rate"', r' = const "uhd_usrp_get_rx_stream"'),
    ("viewDimensions", "desktop", r"^fn (?:gui::module_view::)?read_frame\(",
     r"RangeInclusive::<usize>::contains", r"::from_elem::<u8>|ColorImage::filled"),
    ("sourceCount", "desktop", r"^fn plugins::.*::read\(_1: &mut plugins::Input,",
     r" = Le\(", r"Index<RangeTo<usize>>>::index"),
    ("sourceNonnegative", "desktop", r"^fn plugins::.*::read\(_1: &mut plugins::Input,",
     r" = Ge\(.*const 0_isize", r"Index<RangeTo<usize>>>::index"),
    ("panelIndex", "desktop", r"^fn plugins::.*::set\(_1: &mut plugins::Chain,",
     r"::get_mut::<usize>", r" = copy _\d+\(move _\d+, move _\d+, copy _4\)"),
    ("panelValueRange", "desktop", r"^fn plugins::.*::valid\(_1: &(?:plugins::)?Parameter\)",
     r"RangeInclusive::<f32>::contains", r"switchInt\(copy \(\(\*_1\).4: u32\)"),
    ("layoutDepth", "default", r"^fn remote::parse\(",
     r" = Lt\(.*const remote::LAYOUT_DEPTH\)", r"Vec::<u8>::push\("),
    ("primaryPacket", "default", r"^fn stream::.*::prepare\(_1: stream::Primary,",
     r"RangeInclusive::<usize>::contains", r"UdpSink::open\("),
    ("primaryRate", "default", r"^fn stream::.*::prepare\(_1: stream::Primary,",
     r"AudioRate::new\(", r"UdpSink::open\("),
    ("uniqueFallback", "default", r"^fn selected_device\(",
     r" = Eq\(.*const 1_usize\)", r"serde_json::Map.*::values\("),
    ("soapyVersion", "default", r"^fn native::soapy::library\(",
     r"PartialEq.*::eq\(", r"::Ok\(move "),
    ("soapyNonNull", "default", r"^fn native::soapy::library\(",
     r"::is_null\(", r"CStr::from_ptr"),
    ("panelRange", "desktop", r"^fn plugins::.*::set\(_1: &mut plugins::Chain,",
     r"Parameter::valid\(", r" = copy _\d+\(move _\d+, move _\d+, copy _4\)"),
    ("panelDescriptor", "desktop", r"^fn plugins::.*::load\(",
     r"Parameter::valid\(", r"Parameter>::push\("),
    ("soapyReceiver", "desktop", r"^fn source::soapy::open\(",
     r" = receiver\(", r"Device::set_sample_rate\("),
    ("soapyGain", "desktop", r"^fn source::soapy::controls\(",
     r"RangeInclusive::<f64>::contains", r"Device::set_gain_element::<"),
    ("soapyRate", "desktop", r"^fn source::soapy::open\(",
     r"validate_rate\(", r"Device::rx_stream::<"),
    ("speakerRate", "desktop", r"^fn audio::.*::open_for_source\(",
     r"RangeInclusive::<u32>::contains", r"::supported_output_configs\("),
    ("instanceConsent", "desktop", r"^fn (?:gui::)?instances::.*::apply\(_1: &Manager,",
     r" = copy \(\(\*_1\)\.1: bool\)", r"String>::push\("),
]
# Require the same signal checks on all three receiver front ends.
for profile in ["desktop", "android", "ipad"]:
    for name, fn, gate, op in [
        ("GainFloor", r"(?:quality::)?stable_level\(",
         r"::max\(copy _2, copy _3\)", r"::clamp\("),
        ("CwSpan", r"quality::.*::push\(_1: &mut (?:quality::)?CwAverage,",
         r" = (?:quality::)?cw_span\(", r" = Div\(const (?:0\.5|1)f32,"),
        ("AutoStrength", r"(?:spectral::)?auto_strength\(",
         r"::min\(.*const 13_u8", r" = MulWithOverflow\(.*const 5_u8"),
        ("AutoClamp", r"(?:spectral::)?auto_strength\(",
         r"::min\(.*const 65_u8", r"::clamp\("),
        ("PilotScale", r"(?:quality::)?pilot_scale\(",
         r"::min\(.*const 65_u8", r" = AddWithOverflow\("),
        ("DsbBand", r"(?:spectral::)?dsb_top\(",
         r"::min\(.*const 3600_u32", r" = MulWithOverflow\("),
        ("CorrectionBeforeMix", r"dsp::.*::process\(_1: &mut (?:dsp::)?Channel,",
         r" = (?:quality::)?correction_limit\(", r"Osc::tick\("),
        ("FractionalBank", r"dsp::.*::push\(_1: &mut (?:dsp::)?Resampler,",
         r" = (?:quality::)?phase_index\(", r"Vec<(?:std::vec::)?Vec<f32>> as std::ops::Index<usize>>::index\("),
        ("LookbackWrite", r"quality::.*::step\(_1: &mut (?:quality::)?Gate,",
         r"::index_mut\(", r"(?:quality::)?gate_hold\("),
        ("SuppressionBound", r"spectral::.*::process\(_1: &mut (?:spectral::)?Enhancer,",
         r"::min\(.*const 100_u8", r"Enhancer::transform\("),
        ("SurfaceLatitude", r"(?:ads::)?ground_fix\(", r" = Gt\(.*const 90f64", r" = (?:ads::)?zones\("),
        ("AprsPair", r"(?:packet::)?compressed\(", r" = (?:packet::)?base91\(", r" = Gt\(.*const 180f64"),
        ("ReplayAge", r"(?:monitor::)?report_delay\(", r"::checked_sub\(", r" = Lt\("),
        ("MarkerClock", r"(?:sink::)?marker_ms\(", r"::checked_sub\(", r"::checked_div\("),
        ("MarkerCreate", r"sink::.*::annotate\(_1: &mut Recorders,", r" = (?:sink::)?marker_ms\(", r"File::create_new::"),
        ("ActivityDuration", r"traffic::.*::cell\(_1: u64,", r"::clamp\(", r" = MulWithOverflow\(.*const 2000_u64"),
        ("ActivityIndex", r"traffic::.*::timeline\(_1: &(?:traffic::)?Band,", r"Band::cell\(", r"BTreeMap.*::entry\("),
        ("OptInSurvey", r"reception::.*::update\(_1: &mut (?:reception::)?Monitor,", r"Survey::running\(", r"Survey::observe\("),
        ("DualAisDial", r"decoder::.*::setup\(", r" = (?:decoder::)?ais_shift\(", r"Signals::dual\("),
        ("TrackExpiry", r"signals::.*::expire\(_1: &mut (?:signals::)?Track,", r" = (?:signals::)?fresh\(", r"String::clear\("),
        ("ReportBound", r"signals::.*::log\(_1: &mut (?:signals::)?Signals,", r"VecDeque.*::len\(", r"VecDeque.*::push_back\("),
        ("TargetRange", r"traffic::.*::ingest\(_1: &mut (?:traffic::)?Board,", r" = (?:traffic::)?course\(", r" = (?:traffic::)?sector\("),
        ("ReportFilter", r"traffic::.*::export\(_1: &(?:traffic::)?Board,", r"Board::reports\(", r"to_vec::<.*Report"),
        ("MeteorWidth26", r"dsp::.*::meteor\(_1: u32,", r" = (?:dsp::)?meteor_fits\(", r"(?:Resampler::new|Tap::channel)\("),
        ("RdsTextWindow26", r"rds::.*::recover\(_1: &(?:rds::)?Phase,", r" = (?:rds::)?repair_window\(", r"Phase::group\("),
        ("CallSelection26", r"monitor::.*::select\(_1: &(?:monitor::)?Calls,", r"Iterator>::find::", r" = (?:monitor::)?call_delay\("),
        ("AcarsFrame26", r"(?:signals::)?acars::.*::push\(_1: &mut (?:acars::)?Acars,", r"Frame::push\(", r"Track::new\("),
        ("UatFrame26", r"(?:signals::)?uat::.*::push\(_1: &mut (?:uat::)?Uat,", r"Path::push\(", r" = (?:uat::)?decode_downlink\("),
        ("MartinPixels26", r"(?:signals::)?martin::.*::push\(_1: &mut (?:martin::)?Martin,", r"Vec::<u8>::resize\(", r"Vec<u8> as .*IndexMut<usize>>::index_mut\("),
        ("NoiseProbe27", r"dsp::.*::median_power_db\(_1: &mut (?:dsp::)?Spectrum\)", r"Spectrum::transform\(", r"::select_nth_unstable_by"),
        ("NoiseLevel27", r"scan::.*::guard_block\(_1: &mut (?:scan::)?Noise,", r" = (?:scan::)?full_band\(", r" = (?:scan::)?guarded_density\("),
        ("GroupCapture27", r"aviation::.*::new\(_1: &(?:options::)?Options,", r"Vfo::in_capture\(", r"Channel::with_phase\("),
        ("SpeechDetection27", r"(?:dsp::)?quality::.*::voice\(_1: &mut (?:quality::)?SyncAm,", r"SyncAm::step\(", r"f32>::clamp\("),
        ("AircraftCache27", r"traffic::.*::ingest\(_1: &mut (?:traffic::)?Board,", r"VecDeque.*::clear\(", r" = (?:traffic::)?sample\("),
        ("GroupPriority27", r"aviation::.*::process\(_1: &mut (?:aviation::)?Bank,", r" = (?:aviation::)?choose\(", r"::swap::"),
        ("AirChecksum", r"(?:signals::)?ads::.*::push\(_1: &mut (?:ads::)?Air,", r" = (?:ads::)?crc\(", r"Air::report\("),
        ("RadioPacketChecksum", r"(?:packet::)?frame\(_1: &\[bool\]", r" = (?:packet::)?crc\(", r"Vec::<u8>::truncate\("),
        ("TrackLimit", r"signals::.*::record\(_1: &mut (?:signals::)?Signals,", r"VecDeque.*::len\(", r"VecDeque.*::push_front\("),
        ("ReplaySelection", r"replay::.*::export\(_1: &mut (?:replay::)?Replay,", r"Ring::slice\(", r"Builder::spawn::"),
        ("RobotLine", r"(?:signals::)?robot::.*::push\(_1: &mut (?:robot::)?Robot,", r"Vec::<f32>::resize\(.*const 6768_usize", r" = (?:robot::)?sample\("),
        ("SignalFilter", r"decoder::.*::process\(", r"Tap::process\(", r"Signals::receive\("),
    ]:
        checks.append((profile + name, profile, "^fn " + fn, gate, op))

# Follow the decoder, return stream and control boundaries in both GUI builds.
for profile in ["desktop", "android"]:
    for name, fn, gate, op in [
        ("DecoderBookmark", r"gui::.*::restore\(_1: &(?:gui::)?Bookmark,", r"validate_rate\(", r" = (?:gui::)?tune_bookmark\("),
        ("ImportRate", r"gui::profile::load\(", r"validate_rate\(", r"Settings::validate\("),
        ("BookmarkLock", r"gui::.*::recall\(", r"Panel::unlocked\(", r" = (?:gui::)?tune_bookmark\("),
        ("PreviousLock", r"gui::.*::previous\(_1: &mut (?:gui::)?Radio\)", r"Panel::unlocked\(", r"select_frequency\("),
        ("ScanExclusions", r"scan::.*::search\(_1: &mut Scanner,", r"ScanRange::next\(", r"Scanner::skip_avoided\("),
        ("SplitOpen", r"sink::.*::room\(_1: &mut Series,", r" = wav\(", r"::replace::<"),
        ("BookmarkMaximum", r"(?:gui::)?tune_bookmark\(", r"Mode::max_bandwidth\(", r"Vfo::set_mode\("),
        ("BookmarkWidth", r"(?:gui::)?tune_bookmark\(", r"Mode::min_bandwidth\(", r"Vfo::set_mode\("),
        ("ScanBounds", r"scan::.*::validate\(_1: (?:scan::)?ScanRange,", r"Vfo::dial_limits\(", r" = inside\("),
        ("RecorderCommit", r"sink::.*::configure\(_1: &mut Recorders,", r"RangeInclusive::<f32>::contains", r"Recorders::commit\("),
        ("SpyDevice", r"spyserver::.*::open\(_1: TcpStream,", r" = capabilities\(", r" = saved_settings\("),
        ("OccupiedBand", r"engine::select_frequency\(", r"Vfo::dial_limits\(", r"\(\(\*_\d+\)\.\d+: (?:i32|u64)\) = "),
        ("CenterBounds", r"engine::select_frequency\(", r"::checked_add_signed\(", r"\(\(\*_\d+\)\.0: u64\) = "),
        ("BookmarkFilter", r"(?:gui::)?tune_bookmark\(", r"\(\(\*_\d+\)\.\d+: u32\) = ", r"engine::select_frequency\("),
        ("PageOrder", r"adjacent\(", r"::sort_unstable_by_key", r"::index\("),
        ("DialBounds", r"parse_dial\(", r"RangeInclusive::<f64>::contains", r"::then::<u64"),
        ("InputFormat", r"input_named\(", r"::supported_input_configs\(", r" = capture::<"),
        ("ReturnLimit", r"routes\(", r" = Lt\(.*MAX_RETURNS", r"::push\("),
        ("ReturnChannel", r"routes\(", r"RangeInclusive::<usize>::contains", r"BTreeSet::<&str>::insert"),
        ("VideoBounds", r"packets::.*::emit\(_1: &mut Packets,", r" = Lt\(.*const 965_usize", r"start: const 25_usize, end: const 965_usize"),
        ("TelemetryText", r"packets::.*::emit\(_1: &mut Packets,", r"::take\(.*const 512_usize", r"Vec::<std::string::String>::push\("),
        ("TelemetryHistory", r"decoder::.*::ingest\(_1: &mut FalconOutput,", r"VecDeque.*::len\(", r"VecDeque.*::push_back\("),
        ("FilterIndex", r"preset_bandwidth\(", r" = Le\(copy _15, copy _12\)", r" = MulWithOverflow\("),
        ("FilterRange", r"preset_bandwidth\(", r" = Lt\(const 0_u32, copy _2\)", r"<u32 as Ord>::clamp\("),
        ("SpyInfo", r"capabilities\(", r" = Ge\(.*const 48_usize", r" = (?:spyserver::)?word\("),
        ("SpyGain", r"spyserver::.*::configure_hardware\(", r"<u32 as Ord>::min\(", r" = setting\("),
        ("SpyFinite", r"spyserver::.*::configure_hardware\(", r"::is_finite\(", r" = setting\("),
        ("SddcNyquist", r"tap\(", r" = Le\(copy _2,", r"Tap::real\("),
        ("SddcPath", r"wideband::open\(", r"Path::is_absolute\(", r' = const "sddc_set_firmware_path"'),
        ("SddcFile", r"wideband::open\(", r"Path::is_file\(", r' = const "sddc_open"'),
        ("WheelMinimum", r"step_frequency\(", r"<i32 as Ord>::max\(", r" = Div\("),
        ("SelectedStation", r"(?:gui::)?bookmarks::.*::selected_export\(", r"Bookmark\]>::get::<usize>", r"Bookmark>::push\("),
        ("SelectionNonempty", r"(?:gui::)?bookmarks::.*::selected_export\(", r"Bookmark>::is_empty", r"List::export\("),
        ("BridgeCount", r"(?:native::)?bridge::.*::parse\(_1: &mut Bridge\)", r"RangeInclusive::<usize>::contains", r"::as_chunks::<8>"),
        ("BridgeGeneration", r"(?:native::)?bridge::.*::parse\(_1: &mut Bridge\)", r" = Eq\(", r"VecDeque.*::push_back\("),
        ("BridgeLevel", r"(?:native::)?bridge::.*::parse\(_1: &mut Bridge\)", r" = Le\(.*const 16f32", r"VecDeque.*::push_back\("),
        ("FicGroup", r"fibs\(", r"::as_chunks::<2304>", r" = viterbi\("),
        ("FibCrc", r"fibs\(", r" = (?:dab::)?crc\(", r"Vec::<\[u8; 32\]>::push\("),
        ("OverlayLabel", r"plugins::.*::exchange\(", r"Overlay::text\(", r"Vec::<Marker>::push\("),
        ("PlotCount", r"plugins::.*::plots\(", r"TryFrom<i32>>::try_from\(", r"::to_vec\("),
        ("PlotValues", r"plugins::.*::plots\(", r"Iterator>::all::<", r"::to_vec\("),
        ("MessageResult", r"plugins::.*::exchange\(", r" = Eq\(.*const 1_i32", r"Vec::<\(usize, Message\)>::push\("),
        ("LabelEncoding", r"plugins::.*::text\(_1: &Overlay\)", r"from_utf8\(", r"::chars\("),
        ("UdpRoute", r"stream::.*::open\(_1: &stream::Route,", r"Route::validate\(", r"UdpSink::open\("),
        ("TcpRoute", r"stream::.*::open\(_1: &stream::Route,", r"Route::validate\(", r"stream::Sink::open\("),
        ("TemplateSize", r"recorder_template\(", r" = Le\(.*const 255_usize", r"recording_name\("),
        ("SpeechPhase", r"decoder::.*::trace\(_1: &Speech\)", r"::skip\(", r"::step_by\("),
        ("BurstSync", r"digital::.*::push\(_1: &mut Symbols,", r"Framer::feed\(", r"Write>::write_all|Packets::accept\("),
    ]:
        checks.append((profile + name, profile, "^fn " + fn, gate, op))

checks += [
    ("ipadCenterCalculation", "ipad", r"^fn receiver_at\(",
     r" = capture_center\(", r"Settings::validate\("),
    ("ipadRecorderCommit", "ipad", r"^fn sink::.*::configure\(_1: &mut Recorders,",
     r"RangeInclusive::<f32>::contains", r"Recorders::commit\("),
    ("ipadReceiverBeforeStart", "ipad", r"^fn sdr_begin_at::\{closure#0\}\(",
     r"Dial::settings\(", r"Session::start\("),
    ("ipadReceiverBeforeAdjustment", "ipad", r"^fn sdr_adjust::\{closure#0\}\(",
     r"Dial::settings\(", r"Panel::send\("),
    ("ipadSettingsFromReceiver", "ipad", r"^fn app::.*::settings\(_1: &(?:app::)?Dial,",
     r" = receiver_at\(", r" = secondary\("),
    ("ipadRestoreRate", "ipad", r"^fn restore_capture\(",
     r"validate_rate\(", r"select_frequency\("),
    ("ipadGainBeforeConnect", "ipad", r"^fn usb::open\(",
     r" = gain\(", r"usb::sdr_connect\("),
    ("ipadCenterBeforeConnect", "ipad", r"^fn usb::open\(",
     r"TryInto<u32>>::try_into\(", r"usb::sdr_connect\("),
    ("ipadWindowBeforeRead", "ipad", r"^fn usb::.*::read\(_1: &mut usb::Radio,",
     r"Window::plan\(", r"Radio::copy_pairs\("),
    ("ipadRecheckBeforePublish", "ipad", r"^fn usb::.*::read\(_1: &mut usb::Radio,",
     r"Window::intact\(", r"Radio::publish\("),
    ("ipadStaleBeforeDecode", "ipad", r"^fn usb::.*::read\(_1: &mut usb::Radio,",
     r" = (?:ipad::)?stuck\(", r"Format::decode\("),
    ("ipadPublishBeforeDecode", "ipad", r"^fn usb::.*::read\(_1: &mut usb::Radio,",
     r"Radio::publish\(", r"Format::decode\("),
    ("ipadPairsBeforeDecode", "ipad", r"^fn usb::.*::read\(_1: &mut usb::Radio,",
     r"::as_chunks::<2>\(", r"Format::decode\("),
    ("ipadSpaceBeforeCopy", "ipad", r"^fn usb::.*::copy_pairs\(",
     r"Vec::<u8>::resize\(", r"usb::sdr_copy\("),
    ("ipadSplitBeforeCopy", "ipad", r"^fn usb::.*::copy_pairs\(",
     r"Window::spans\(", r"usb::sdr_copy\("),
    ("ipadGainBeforeControl", "ipad", r"^fn usb::.*::configure_rtl\(",
     r" = gain\(", r"usb::sdr_gain\("),
    ("ipadFrequencyBeforeTune", "ipad", r"^fn usb::.*::tune\(",
     r"TryInto<u32>>::try_into\(", r"usb::sdr_tune\("),
    ("ipadCaptureBeforeMix", "ipad", r"^fn dsp::.*::process\(_1: &mut (?:dsp::)?Channel,",
     r"Vfo::in_capture\(", r"Osc::tick\("),
    ("rfnmRowCount", "desktop", r"^fn rfnm_paths\(",
     r"RangeInclusive::<i32>::contains", r"Index<RangeTo<usize>>>::index\("),
    ("rfnmPort", "desktop", r"^fn rfnm_row\(",
     r" = Le\(.*const 8_u8", r" = Lt\(.*const 9_usize"),
    ("rspDiscoveryVersion", "desktop", r"^fn sdrplay::enumerate::\{closure#0\}\(",
     r"sdrplay::compatible\(", r"zeroed::<\[sdrplay::Descriptor; 16\]>"),
    ("rspDiscoveryCount", "desktop", r"^fn sdrplay::enumerate::\{closure#0\}\(",
     r" = Le\(.*const 16_u32", r"::take\("),
]

out = header()
audit = []
assert len({c[0] for c in checks}) == len(checks), "Duplicate Lean certificate name"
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
    out += cert(name, "Sites", sites, "guarded")
    audit.append((name, profile, title, sorted(gates), sorted(ops)))
(dst / "Guards.lean").write_text(out + "end Radio.Extracted\n")
(base / "guard-sites.json").write_text(json.dumps(audit, indent=2) + "\n")


def variants(source, name):
    data = (repo / "src" / source).read_text()
    body = re.search("pub enum " + name + r" \{([^}]+)\}", data)[1]
    # A default marker doesn't change a variant's discriminant.
    body = re.sub(r"(?m)^\s*#\[default\]\s*", "", body)
    fields = [i.strip() for i in body.split(",") if i.strip()]
    assert all(re.fullmatch(r"[A-Za-z0-9]+", v) for v in fields)
    return fields


def lookup(profile, method, names):
    """Evaluate only MIR functions matching this switch/constant/goto/return grammar."""
    # Several modules define bandwidth. A table must take exactly one
    # argument of the expected type. rustc sometimes elides the module path.
    parameter = {
        "bandwidth": r"(?:dsp::)?Mode",
        "strength": r"(?:filters::)?NrPreset",
        "width": r"(?:source::)?Format",
        "bits": r"(?:sink::)?Encoding",
        "paced": r"&(?:source::)?SourceConfig",
        "tunable": r"(?:source::)?Input",
    }[method]
    signature = re.compile(rf"(?:^fn |::){method}\(_1: {parameter}\)")
    candidates = [x for x in allMir[profile] if signature.search(x[0])]
    if len(candidates) != 1:
        raise ValueError(f"{profile} expected one {method} table, found {len(candidates)}")
    title, bs = candidates[0]
    m = re.fullmatch(
        r"_2 = discriminant\((?:_1|\(\(\*_1\)\.1: source::Input\))\);\s+switchInt\(move _2\) -> \[(.*)\];",
        bs[0][4].strip(),
    )
    assert m, title
    cases = dict(pair.split(": bb") for pair in m[1].split(", "))
    assert set(cases) <= set(map(str, range(len(names)))) | {"otherwise"}
    values = []
    for i in range(len(names)):
        body = bs[int(cases.get(str(i), cases["otherwise"]))][4].strip()
        m = re.fullmatch(
            r"_0 = const (true|false|[0-9]+)(?:_usize|_u32|_u16|_u8)?;\s+goto -> bb(\d+);", body
        )
        assert m and bs[int(m[2])][4].strip() == "return;", body
        values.append(m[1])
    return values


out = "import Std\nnamespace Radio.Tables\n"
for enumName, filename, methods in [
    ("Mode", "dsp.rs", ["bandwidth"]),
    ("NrPreset", "filters.rs", ["strength"]),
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
        for prof in ["default", "core", "android", "unit", "ipad"]:
            assert lookup(prof, method, names) == vals
        ty = "Bool" if vals[0] in ("true", "false") else "Nat"
        out += "def " + method + " : " + enumName + " → " + ty + "\n"
        for name, value in zip(names, vals):
            out += f"  | .{name} => {value}\n"
# Match the iPad build against the test build that exercises the same receiver.
ipad_mir = [(logs / f"{profile}.mir").read_text() for profile in ("unit", "ipad")]
for name, ty, target in [("OFFSET", "u32", "ipadOffset"), ("RATE", "u32", "ipadRate"),
                         ("FFT", "usize", "ipadFFT")]:
    pattern = rf"^const ipad::{name}: {ty} = const (\d+)_{ty};$"
    values = [re.findall(pattern, data, re.M) for data in ipad_mir]
    assert len(values[0]) == 1 and values[0] == values[1], (name, values)
    out += f"def {target} : Nat := {values[0][0]}\n"
paths = [
    (module.parent / entry).resolve()
    for module in (repo / "src/bandplans.rs", repo / "src/gui/assets.rs")
    for entry in re.findall(r'include_str!\("(.+?)"\)', module.read_text())
]
assert len(set(paths)) == len(paths)
assert {p for p in paths if "bandplans" in p.parts} == set((repo / "assets/bandplans").glob("*.json"))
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
    ("MIN_VFOS", "engine.rs"),
    ("ATV_WIDTH", "decoder.rs"),
    ("PLUTO_SAMPLES", "native/pluto.rs"),
    ("MAX_INSTANCES", "options.rs"),
    ("MAX_IQ_RATE", "source.rs"),
    ("MAX_BANDWIDTH", "native/pluto.rs"),
    ("MAX_FFT", "engine.rs"),
    ("MAX_FPS", "engine.rs"),
    ("PLOT_POINTS", "decoder.rs"),
    ("AUDIO_PRIME", "native/bridge.rs"),
    ("IQ_PRIME", "native/bridge.rs"),
    ("MAX_TEXT_BYTES", "plugins.rs"),
    ("PANEL_ITEMS", "plugins.rs"),
    ("ANY_TONE", "filters.rs"),
    ("DESKTOP_MIB", "gui/scope.rs"),
    ("MOBILE_MIB", "gui/scope.rs"),
    ("LAYOUT_DEPTH", "remote.rs"),
    ("AVHRR_BANDS", "gui/preview.rs"),
    ("SPLIT_MIN_PERCENT", "gui/scope.rs"),
    ("SPLIT_MAX_PERCENT", "gui/scope.rs"),
    ("VIEW_WIDTH", "gui/module_view.rs"),
    ("VIEW_HEIGHT", "gui/module_view.rs"),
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
    val = re.search("const " + var + r": (?:usize|u32|u64|u16|u8) = ([0-9_]+);", raw)[1]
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
native = (repo / "src/native.rs").read_text()
driver_table = native.split("pub const DRIVERS:", 1)[1].split("];", 1)[0]
drivers = re.findall(r'\("([a-z0-9-]+)", "[^"]+", ([\d_]+)\)', driver_table)
assert drivers and len(set(d[0] for d in drivers)) == len(drivers) == driver_table.count('("')
out += f"def vendorRates : List Nat := {[int(d[1]) for d in drivers]}\n"
out += f"def driverNames : List String := {json.dumps([d[0] for d in drivers])}\n"
receiver = (repo / "src/source.rs").read_text()
[rsp_bw] = re.findall(r"pub const RSP_BW: \[u32; 8\] = \[([0-9_,\s]+)\];", receiver)
out += f"def rspBandwidths : List Nat := {[int(v) for v in rsp_bw.split(',') if v.strip()]}\n"
for filename, key in [("native/bridge", "CAP"), ("native/bridge", "MAX_RETURNS"), ("decoder/dab", "FFT"), ("decoder/dab", "PREFIX")]:
    raw = (repo / "src" / (filename + ".rs")).read_text()
    [val] = re.findall(r"const " + key + r": usize = ([0-9_]+);", raw)
    out += f"def {key} : Nat := {int(val)}\n"
[mode_table] = re.findall(r"pub const AIR_MODES: \[u8; 3\] = \[([0-9, ]+)\];", receiver)
modes = [int(v) for v in mode_table.split(",")]
for name in ["SENSITIVE", "LINEAR", "MANUAL"]:
    [slot] = re.findall(r"pub const " + name + r": u8 = AIR_MODES\[(\d+)\];", receiver)
    out += f"def {name} : Nat := {modes[int(slot)]}\n"
for func, table, kind, pattern in [
    ("pluto", "plutoModes", "String", r'"([a-z_]+)"'),
    ("blade", "bladeModes", "Nat", r'(\d+)'),
]:
    body = receiver.split("fn " + func + "(self)", 1)[1].split("}", 1)[0]
    pairs = re.findall(r"Self::(\w+) => " + pattern, body)
    assert [k for k, _ in pairs] == ["Manual", "Fast", "Slow", "Hybrid"]
    values = [int(v) if kind == "Nat" else v for _, v in pairs]
    out += f"def {table} : List {kind} := {json.dumps(values)}\n"
[if_table] = re.findall(r"pub const LOW_IF: [^\n]+ = \[\n(.*?)\n\];", receiver, re.S)
presets = re.findall(r"\((\d+), (\d+), (\d+), (\d+)\)", if_table)
assert len(presets) == 6
out += f"def lowIf : List (Nat × Nat × Nat × Nat) := {[tuple(map(int, x)) for x in presets]}\n"
panel = (repo / "src/native/panel.rs").read_text()
fields = re.findall(r'field!\(\w+, "[^"]+", (\d+), (\d+), (\d+), (\d+)\)', panel)
assert fields and len(fields) == panel.count("field!(")
out += f"def byteKnobs : List (Nat × Nat × Nat × Nat) := {[tuple(map(int, x)) for x in fields]}\n"
decoder = (repo / "src/decoder.rs").read_text()
for key in ["pager", "meteor"]:
    [body] = re.findall(r"matches!\(opt\." + key + r"_baud, ([0-9 |]+)\)", decoder)
    out += f"def {key}Rates : List Nat := {[int(n) for n in body.split('|')]}\n"
for key in ["IDLE", "SYNC"]:
    [code] = re.findall(r"const " + key + r": u32 = (0x[0-9a-f]+);", decoder)
    out += f"def {key} : Nat := {int(code, 16)}\n"
bridge = (repo / "android/app/src/main/java/io/github/juanaroig/sdrrs/UsbActivity.java").read_text()
statuses = re.findall(r"\b([A-Z_]+) = (-\d+)", bridge)
assert [k for k, _ in statuses] == [
    "WAIT", "NO_HOST", "NO_DEVICE", "DENIED", "DETACHED", "OPEN_FAILED"
]
for key, val in statuses:
    out += f"def USB_{key} : Int := {int(val)}\n"
[vendor] = re.findall(r"device\.getVendorId\(\) == (0x[0-9a-f]+)", bridge)
products = re.findall(r"device\.getProductId\(\) == (0x[0-9a-f]+)", bridge)
family_ids = re.findall(r'"([a-z0-9]+)" => Some\((\d+)\)', native)
assert [name for name, _ in family_ids] == ["hackrf", "airspy", "airspyhf", "hydrasdr"]
out += f"def familyIds : List Nat := {[int(i) for _, i in family_ids]}\n"
patterns = re.findall(r"case ([1-4]): return (.*);", bridge)
assert len(patterns) == 4 and "matchesFamily(dev, 2)" in patterns[-1][1]
entries = []
for family, expr in patterns:
    [vid] = re.findall(r"vendor == (0x[0-9a-f]+)", expr)
    for pid in re.findall(r"product == (0x[0-9a-f]+)", expr):
        entries.append(f"({family}, {vid}, {pid})")
out += "def vendorUsb : List (Nat × Nat × Nat) := [" + ", ".join(entries) + "]\n"
for constant in ["W","H"]:
    [n] = re.findall(r"const " + constant + r": usize = (\d+);", (repo/"src/gui/scope.rs").read_text())
    out += f"def waterfall{constant} : Nat := {n}\n"
out += f"def usbVendor : Nat := {vendor}\n"
out += "def usbProducts : List Nat := [" + ", ".join(products) + "]\n"
(dst / "Tables.lean").write_text(out + "end Radio.Tables\n")
