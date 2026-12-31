import Radio.Flight27
import Radio.Decoders26
import Radio.Receiver25
import Radio.Fidelity
import Radio.Field
import Radio.Mobile
import Radio.Signals
import Radio.Tracking
import Radio.ReceiverTools
import Radio.ReceiverState
import Radio.Listening
import Radio.History
import Radio.Delivery
import Radio.Operation
import Radio.Bindings
import Radio.Gestures
open Radio.Tables Radio.Tuning Radio.Operation Radio.Ipad

open Radio.ReceiverTools
open Radio.ReceiverState
open Radio.Flight27
def main : IO Unit := do
  for (m,i) in Radio.Bindings.receiverModes.zipIdx do
    let lo := Radio.Bindings.minBandwidth m
    let hi := Radio.Bindings.maxBandwidth m
    let base := Radio.Tables.bandwidth m
    for w in [0,lo-1,lo,base,hi,hi+1,4294967295] do
      IO.println s!"filterWidth {i} {w} {base} {(Radio.Gestures.channelWidth m w).getD 0}"
    for d in ([-1000000,-1000,-1,0,1,1000,1000000] : List Int) do
      IO.println s!"filterDrag {i} {base} {d} {Radio.Gestures.resized m base d}"
  for s in ([-125000,-95000,-65000,-40000,-22000] : List Int) do
    for d in ([-18000,0,2999,3000,3001,12000,22000] : List Int) do
      for prev in ([-6000,0,1500,14000] : List Int) do
        for t in [0,250,1000,10000] do
          let (level, carry) := guardLevel s (s+d) (s+prev) t
          IO.println s!"gate27 {s} {s+d} {s+prev} {t} {level} {carry}"
  for k in [117999:137001] do
    IO.println s!"air27 {k} {((carrier k).getD 0)}"
  for c in [:2049] do
    IO.println s!"alt27 {c} {((Radio.Flight27.selected c).getD 99999)}"
  for c in [:513] do
    for d in [true,false] do
      IO.println s!"vv27 {c} {d} {((vertical c d).getD 99999)}"
  for n in [0,1,6000,6001,6002,18446744073709551615] do
    for o in [0,1,6000,18446744073709551614] do
      IO.println s!"trail27 {n} {o} {connected n o}"
  for live in [:64] do
    for am in [0,1,2,8,21,42,63] do
      for held in [0,1,2,4,8,16,32] do
        IO.println s!"pick27 {live} {am} {held} {pick live am held}"
  for df in [:32] do
    for s in [false,true] do
      for r in [false,true] do
        for p in [false,true] do
          IO.println s!"cancel27 {s} {r} {df} {p} {cancel s r df p}"
  for n in [11,12,14,15,30] do
    for p in [0,999,1000] do
      for a in [2,3,4] do
        for f in [1,2,3] do
          IO.println s!"keep27 {n} {p} {a} {f} {keep 12 n p 3 a 2 f}"
  for air in [false, true] do
    for now in [300001, 18446744073709551614] do
      let fixes := [none, some (now-300001), some (now-300000), some (now-299999),
                    some (now-12000), some (now-11999), some now, some (now+1)]
      for a in fixes do
        for b in fixes do
          let count := Radio.Decoders26.recentPositions air now [a, b]
          IO.println s!"positions26 {air} {now} {(a.map Int.ofNat).getD (-1)} {(b.map Int.ofNat).getD (-1)} {count}"
  for t in [0,1,999,1000,8000,30000,30001] do
    for m in [0,1000,1001,1700,1701,22000,22001] do
      IO.println s!"credible26 {t} {m} {Radio.Decoders26.credible t m}"
  for o in [0,11,12,24,80,1000] do
    for n in [o,o+2,o+3,o+o/8,o+o/8+1] do
      for ppm in [0,999,1000] do
        IO.println s!"gain26 {o} {n} {ppm} {Radio.Decoders26.improves o n ppm}"
  for df in [4,11,17,18] do
    for tc in [:32] do
      for known in [false,true] do
        for weak in [false,true] do
          IO.println s!"repair26 {df} {tc} {known} {weak} {Radio.Decoders26.repair df tc known weak}"
  for a in [48,49,50,63] do
    for b in [48,49,50,63] do
      for c in [48,49,50,63] do
        IO.println s!"vote26 {a} {b} {c} {(Radio.Decoders26.vote a b c).getD 256}"
  for b in [72000,80000] do
    for r in [b*2-1,b*2,222222,320000,1024000] do
      for o in [0,r/2-b,r/2-b+1] do
        IO.println s!"meteor26 {r} {b} {o} {Radio.Decoders26.meteorFits r b o}"
  for i in [:6] do
    for a in [i*1664-17,i*1664-16,i*1664,i*1664+16,i*1664+17] do
      IO.println s!"sync26 {a} {Radio.Decoders26.sync a}"
  for i in [:24] do
    IO.println s!"pulse26 {i} {Radio.Decoders26.pulse i}"
  for t in [999,1000,1001] do
    for e in [999,1000,1100,2200] do
      for n in [999,1500,2000] do
        for c in [0,500,999,1000] do
          IO.println s!"retained26 {t} 1000 {e} {n} {c} {Radio.Decoders26.retained t 1000 e n c}"
  for len in [0,1,238,239,240,241] do
    for ones in [:9] do
      IO.println s!"acars26 {len} {ones} {Radio.Decoders26.canAppend len ones}"
  for c in [0,1,19,20,2880,11025,12000] do
    for t in [0,c/2,c*2/3,c] do
      for low in [0,c/3,c/3+1,c/2,c,2*c] do
        IO.println s!"stableReserve {c} {t} {low} {Radio.Receiver25.reserve c t low}"
  for a in [0,1,99,100,101,15000,15001,60000] do
    for n in [0,1,100,15000,15001,60000] do
      let delay := (Radio.Receiver25.rewind a n).map Int.ofNat
      IO.println s!"callRewind {a} {n} {delay.getD (-1)}"
  for hz in [0,1023999,1024000,1024001,2000000,2047999,2048000,2048001,2400000,2400001] do
    IO.println s!"usb25 {hz} {Radio.Receiver25.validRate hz}"
  for n in [0,3759,3760,7519,7520,8192,32768] do
    for same in [true,false] do
      IO.println s!"repeat25 {n} {same} {Radio.Receiver25.stalled n same}"
  for (mode,ratio) in [(0,5),(1,3),(2,3),(3,0)] do
    for n in [0,1,2,3,4,5,255] do
      for p in [0,1,2,3,4,5,6,9,10,11] do
        for mean in [0,1,2] do
          IO.println s!"crest {mode} {n} {p} {mean} {Radio.Fidelity.crestWindows n ratio p mean}"
  for power in [0,64,65,66,70,75,79,80,81,150] do
    for peak in [0,89,90,91,99,100,101,109,110,111,200] do
      for floor in [1,29850,29999,30000] do
        IO.println s!"sidebandLevel {power} {peak} {floor} {Radio.Fidelity.sidebandLevel power peak floor}"
  for (rate,div) in [(48000,1),(960000,16),(1024000,16),(1500000,16),(2400000,32),(3200000,64)] do
    for taps in [63, Radio.Fidelity.taps (rate / div) 760, 767] do
      for p in [0, 1, rate / 2, rate - 1] do
        IO.println s!"sidebandOrigin {rate} {div} {taps} {p} {Radio.Fidelity.sidebandOrigin rate div taps p}"
  for changed in [false, true] do
    for n in [0:151] do
      IO.println s!"voiceHold {n} {changed} {Radio.Fidelity.voiceHold n changed}"
    for w in [0,1,49,50,51,5000,9949,9950,9951,9999,10000] do
      IO.println s!"voiceBlend {w} {changed} {Radio.Fidelity.voiceBlend w changed}"
  for p in [0,1,2,15,16,17,255,256,257] do
    for low in [0,1,16] do
      for high in [1,16,256] do
        IO.println s!"voiceChanged {p} {low} {high} {Radio.Fidelity.voiceChanged p low high}"
  for mode in [0,1] do
    let d := if mode == 0 then Radio.Fidelity.audioDelay else Radio.Fidelity.voiceDelay
    for i in [0:d + 1] do
      let pair := Radio.Fidelity.audioPair d i
      IO.println s!"audioPair {mode} {i} {pair.1} {pair.2}"
  for c in [0:Radio.Fidelity.audioLength] do
    IO.println s!"audioCursor {c} {Radio.Fidelity.advance c}"
  for (g,i) in Radio.Bindings.pilotGroups.zipIdx do
    IO.println s!"pilotGroup {i} {g}"
  for i in [0:128] do
    IO.println s!"audioHop {i} {Radio.Fidelity.nextHop i} {Radio.Fidelity.fade i}"
  for prior in [0,1,2,3,500,1000] do
    for d in [0,35,36,89,90,260,261,479,480,580,581,1000,1040,2000] do
      IO.println s!"voiceMask {prior} {d} {Radio.Fidelity.voiceMemory prior d} {Radio.Fidelity.voiceWeight d}"
  for rate in [8000,44100,48000,96000,768000] do
    for iq in [0,240000,1024000,2048000,3200000,64000000] do
      IO.println s!"rtlReserve {rate} {iq} {Radio.Fidelity.reserve rate iq}"
  for rate in [0,48000,96000,240000,512000,1024000,2048000,61440000] do
    for bw in [0,50,100,760,2700,10000,12500,180000,250000] do
      for off in [0,1024,245000,1000000] do
        IO.println s!"design {rate} {bw} {off} {Radio.Fidelity.taps rate bw} {Radio.Fidelity.bound rate bw off}"
  for n in [1,3,15,64] do
    for output in [1,3,64,48000,240000] do
      for c in [0,output/2,output-1] do
        let p := Radio.Fidelity.phase c output n
        IO.println s!"phaseBank {c} {output} {n} {p.1} {p.2}"
  for old in [0:386] do
    for rising in [true,false] do
      let level := min old 120
      IO.println s!"dspHold {old} {rising} {Radio.Fidelity.hold old rising} {level} {Radio.Fidelity.age level rising}"
  for q in [0:65] do
    for m in [0, 8*q-1, 8*q, 8*q+1, 1024] do
      IO.println s!"fmBackground {m} {q} {Radio.Fidelity.fmBackground m q}"
  for old in [0:66] do
    for db in [0:61] do
      IO.println s!"autoStrength {old} {db} {Radio.Fidelity.autoStrength old db}"
  for w in [0:256] do
    IO.println s!"pilotScale {w} {Radio.Fidelity.pilotScale w}"
    IO.println s!"cwSpan {w} {Radio.Fidelity.cwSpan w}"
  for e in [0,1,6,40,100,512,1000] do
    for f in [0,1,6,40] do
      let t := max e f
      let lo := max (100*f) (97*t)
      for old in [0,lo-1,lo,lo+1,100*t,103*t,103*t+1,200000] do
        IO.println s!"stableLevel {old} {e} {f} {Radio.Fidelity.stableLevel old e f}"
  for width in [0,1,100,374,375,376,5399,5400,5437,5438,7200,46000,2^32-1] do
    IO.println s!"dsbTop {width} {Radio.Fidelity.dsbTop width}"
  for v in [0:8192] do
    IO.println s!"squawk {v} {Radio.Field.identityCode v}"
  for x in [0:256] do
    for (a,b,c,d) in [(x,x,x,x),(x,34,120,99),(48,83,x,33)] do
      IO.println s!"aprs91 {a} {b} {c} {d} {(Radio.Field.unpack a b c d).getD 99999999}"
  for a in ([none,some (-500),some 0,some 100,some 50000] : List (Option Int)) do
    for l in ([none,some (-500),some 0,some 100] : List (Option Int)) do
      for h in ([none,some 0,some 100,some 49999] : List (Option Int)) do
        IO.println s!"altFilter {a.getD 999999} {l.getD 999999} {h.getD 999999} {Radio.Field.accepts a l h}"
  for now in [0,1,1000,15000,16001] do
    for stamp in [0,1,now-1,now,now+1] do
      for n in [0,1,999,1000,15000,60000] do
        IO.println s!"reportDelay {now} {stamp} {n} {(Radio.Field.delay now stamp n).getD 999999}"
  for r in [0,8000,44100,48000,1024000,2000000,64000000] do
    for n in [0,1,2,r-1,r,r+1,2^32-1] do
      IO.println s!"markerMs {n} {r} {(Radio.Field.marker n r).getD 9999999999}"
  for m in [0,1,5,15,16] do
    for t in [0,1,1999,2000,m*2000-1,m*2000,m*60000-1,m*60000,899999,900000] do
      IO.println s!"activityCell {t} {m} {(Radio.Field.cell t m).getD 99}"
  for c in [0,1,2,1024,1025] do
    for n in [0,999,1000,1024000] do
      for lost in [false,true] do
        for slow in [false,true] do
          for audio in [false,true] do
            IO.println s!"rxIssue {c} {n} {lost} {slow} {audio} {Radio.Field.warning c n lost slow audio}"
  for a in [0,99,100,120,199,200,201] do
    for b in [0,100,101,140,200,201] do
      IO.println s!"bandEdge {a} {b} {Radio.Field.intersects 100 200 a b}"
  for limit in [10000,12000,30000,60000,120000,300000,900000] do
    for now in [0,1,limit,limit+1,limit+2] do
      IO.println s!"freshFix {now} 1 {limit} {Radio.Tracking.fresh now 1 limit}"
  for now in [0,7999,8000,8001,60000] do
    for count in [0,1,2,3,128] do
      IO.println s!"centerReady {now} {count} {Radio.Tracking.centerReady now count}"
  for radius in [0,3333,3334,15000,10800000] do
    for d in [0,9999,10000,10001,radius,3*radius-1,3*radius,3*radius+1] do
      IO.println s!"centerGate {d} {radius} {Radio.Tracking.nearCenter d radius}"
  for manual in [none, some 1] do
    for estimate in [none, some 2] do
      for first in [none, some 3] do
        let chosen := Radio.Tracking.ringCenter manual estimate first
        IO.println s!"ringCenter {manual.getD 0} {estimate.getD 0} {first.getD 0} {chosen.getD 0}"
  for deg in [0:721] do
    IO.println s!"sector {deg} {Radio.Tracking.sector deg}"
  for speed in [0,1,59,60,159,600,2048] do
    for minutes in [0,1,2,3,4,5,6,255] do
      IO.println s!"projection {speed} {minutes} {Radio.Tracking.projected speed minutes}"
  for n in Radio.Tracking.dots do
    IO.println s!"historyMenu {n} {Radio.Tracking.historyTitle n}"
  for n in Radio.Tracking.minutes do
    IO.println s!"predictionMenu {n} {Radio.Tracking.predictionTitle n}"
  -- Outside, on each boundary and inside. Include both directions and stationary points.
  let xs : List Int := [-17, 0, 41, 80, 97]
  let ys : List Int := [-12, 0, 16, 40, 67]
  for x in xs do
    for y in ys do
      for u in xs do
        for v in ys do
          IO.println s!"trackGap 0 0 80 40 {x} {y} {u} {v} {Radio.Tracking.clearOfTrack 0 0 80 40 x y u v}"
  for hz in [0,161974999,161975000,162000000,162025000,162025001] do
    IO.println s!"otherShip {hz} {Radio.Tracking.other hz}"
  for n in [0,1,1000,2400,4800] do
    for dwell in [0,1,4800,10001] do
      for elapsed in [0,1,1199,1200,1201,4800] do
        IO.println s!"settled {n} {dwell} {elapsed} {Radio.Tracking.settled n dwell elapsed}"
  for sent in [0,12000,12086,12011,112086,212086,13086] do
    for wanted in [12086,112086,212086,13086,13000] do
      IO.println s!"county {sent} {wanted} {Radio.Tracking.area sent wanted}"
  for code in [1:512] do
    let w := Radio.Tracking.word code
    IO.println s!"dcsWord {code} {w} {w ^^^ 0x7fffff}"
  for i in [false,true] do
    for r in [false,true] do
      for s in [false,true] do
        for k in [0:17] do
          IO.println s!"textPrefix {i} {r} {s} {k} {(Radio.Mobile.prefixLength i r s k).getD 99}"
        for d in [false,true] do
          IO.println s!"autoGain {i} {r} {s} {d} {Radio.Mobile.canLimit i r s d}"
    for x in [0,77,78,197,496,999] do
      IO.println s!"limitGain {x} {i} {Radio.Mobile.limit (if x = 999 then none else some x) i}"
  for r in [0,4,41,99,100,249,250,9999,10000,1000000] do
    for p in [0,99,100,7999,8000,39999,40000,159999,160000,2000000] do
      let (hot, severe, weak, faded) := Radio.Mobile.pressure r p
      IO.println s!"gainPressure {r} {p} {hot} {severe} {weak} {faded}"
  for x in [0,76,77,78,143,144,145,196,197,253,254,999] do
    for h in [0,1,2,255] do
      for w in [0,7,8,255] do
        for s in [false,true] do
          for f in [false,true] do
            let next := Radio.Mobile.decision (if x = 999 then none else some x) h w s f
            IO.println s!"gainStep {x} {h} {w} {s} {f} {next.getD 999}"
  for rate in [1,1024000,2000000] do
    for samples in [0,1,rate-1,rate,rate+1] do
      IO.println s!"usbRetry {rate} {samples} {Radio.Mobile.canRestart rate samples}"
  for w in [0,1,2,3,1250000,2097151,2097152,2097153,18446744073709551615] do
    IO.println s!"liveEdge {w} {Radio.Mobile.liveEdge w}"
  for old in [0,1,2,120,239,240] do
    for opened in [true,false] do
      for soft in [true,false] do
        IO.println s!"ramp {old} {opened} {soft} {Radio.Signals.ramp old opened soft}"
  for frames in [0,1,48000,96001,2000000] do
    for rate in [48000,1024000,2000000] do
      for lag in [0,1,2,60] do
        for len in [0,1,5] do
          let (a,b) := Radio.Signals.clipFrames frames (lag*rate) (len*rate)
          IO.println s!"excerpt {frames} {rate} {lag} {len} {a} {b}"
  for h in [0,1,6,23,24,99] do
    for m in [0,15,30,59,60,99] do
      let code := h*100+m
      IO.println s!"sameTime {code} {(Radio.Signals.duration code).getD 99999}"
  for i in [0:7] do
    IO.println s!"weatherBand {i} {Radio.Signals.weatherHz i}"
  for hold in [false,true] do
    for mask in [0:8] do
      let blocked := [0,1,2].filter fun i => mask.testBit i
      let start := Radio.Signals.allowed [0,1,2] blocked []
      let order := match start with
        | some 1 => [2,0,1]
        | some 2 => [0,1,2]
        | _ => [1,2,0]
      let next := Radio.Signals.nextDial (start.getD 99) hold order blocked []
      IO.println s!"exclude {hold} {mask} {start.getD 99} {next.getD 99}"
  for width in [1,3,5,6] do
    for db in [1,30] do
      let hz := (Int.ofNat width) * 1000
      IO.println s!"nearby {width} {db} {Radio.Signals.snap 0 hz (decide (db > 6))}"
  for src in [0,1,2,3,4] do
    for locked in [false,true] do
      for scanning in [false,true] do
        for pending in [false,true] do
          IO.println s!"lock {src} {locked} {scanning} {pending} {canTune src locked scanning pending}"
  for enabled in [false,true] do
    for rx in [false,true] do
      for a in [0:9] do
        for reset in [false,true] do
          let (attempt,wait) := recover enabled rx a reset
          IO.println s!"usb {enabled} {rx} {a} {reset} {attempt} {wait}"
  for rev in [false,true] do
    let order := if rev then [1,0,2] else [1,2,0]
    for mask in [0:8] do
      let chosen := sweep order [if rev then 2 else 0] (fun i => mask.testBit i)
      IO.println s!"sweep {rev} {mask} {chosen.getD 99}"
  for rate in ([250000,1024000,2048000] : List Int) do
    for c in ([99655000,100100000] : List Int) do
      let half := rate / 2 - 90000
      for hz in [c-half-1,c-half,c-1,c,c+1,c+45000,c+245000,c+half,c+half+1] do
        let (ok,out) := restore c hz rate 90000 90000
        IO.println s!"capture {c} {hz} {rate} {ok} {out.center} {out.offset}"
  for iq in [false,true] do
    for pause in [false,true] do
      for ms in [0,25,5000,14999,15000,30000] do
        for dt in [0,1,5000,15001] do
          let s := advance 15000 dt (seek 15000 ms pause iq)
          IO.println s!"seek {iq} {pause} {ms} {dt} {s.delay} {s.paused} {s.preview}"
  for l in [0,1,3,4] do
    for used in [0,l-1,l] do
      for pending in [0,1,3,6] do
        for opened in [false,true] do
          let (n,left) := batch l used pending opened pending
          IO.println s!"rotate {l} {used} {pending} {opened} {n} {left}"
  -- A Hann window with 1024 bins. Log terms are rounded to 0.001 dB.
  for a in ([-160,-110,-90,-30,-1] : List Int) do
    for b in ([-160,-100,-90,-10] : List Int) do
      for (bw,term) in ([(1000,-30103),(10000,-20103),(100000,-10103),(1000000,-103)] : List (Nat × Int)) do
        let estimated := smooth (a*1000+29934) (b*1000+29934)
        IO.println s!"noise {a} {b} {bw} {threshold estimated term}"
  for old in ([-488,-1,0,1,488] : List Int) do
    for m in ([0,1,100000000,2^64-1] : List Int) do
      for r in [0,1,99951100,99951200,99999950,100000000,100000050,100048800,100048900,2^64-1] do
        let answer := correction r m old
        IO.println s!"ppm {r} {m} {old} {answer.isSome} {answer.getD 0}"
  for b in [0,1,2,5,16,1024,268435456] do
    for d in [0,1,2,7,b/2,b/2+1] do
      for n in [0,1,2,3,d,d+1] do
        let r := historySkip b d n
        IO.println s!"window {b} {d} {n} {r.isSome} {r.getD 0}"
  for m in [0,1,64,1024,4095,4096,4097,4294967295] do
    for f in [0,1,2,3,4,6,8] do
      IO.println s!"part {m} {f} {frames m f}"
  for enabled in [true,false] do
    for opened in [true,false] do
      for elapsed in [0,1,14999,15000,15001,100000] do
        IO.println s!"hold {enabled} {opened} {elapsed} {leaveCarrier enabled opened elapsed 15000}"
    for manual in ([-120,-63,0] : List Int) do
      for learned in ([-119,-41,0] : List Int) do
        IO.println s!"gate {enabled} {manual} {learned} {squelch enabled manual learned}"
  for ms in [0,249,250,251,1000,99999] do
    let (stalls, longest) := readHealth 2 500 ms
    IO.println s!"health {ms} {stalls} {longest}"
  for hz in [99700000,99900000,100100000] do
    for observed in [0,99700000,99900000,100100000] do
      let value := if observed == 0 then none else some observed
      IO.println s!"sample {hz} {observed} {Radio.Listening.currentSample value hz}"
  for live in [false,true] do
    for armed in [false,true] do
      for file in [false,true] do
        IO.println s!"indicator {live} {armed} {file} {Radio.Listening.recordingVisible live armed file}"
  for seconds in [1,2,60] do
    let limit := seconds * 48000
    for n in [0,1,limit-1,limit,limit+1,2^64-1] do
      IO.println s!"tail {n} {seconds} {Radio.Listening.tailDone n seconds}"
  for c in [0,1,7,48000,2880000] do
    for n in [0,1,21,48000,10000000] do
      for request in [0,1,2,39,48000,2880001] do
        IO.println s!"lag {request} {c} {n} {Radio.Listening.lag request c n}"
  for n in [0,1,23,600000] do
    for a in [0,1,11,131,610000] do
      for b in [0,1,8,23,232,700000] do
        let (start,count) := Radio.Listening.clip a b n
        IO.println s!"clip {a} {b} {n} {start} {count}"
  for code in [1:205] do
    IO.println s!"af {code} {Radio.Listening.af code}"
  for index in [0:64] do
    for dash in [true,false] do
      IO.println s!"cw {index} {dash} {Radio.Listening.symbol index dash}"
  for attempt in [0:16] do
    IO.println s!"retry {attempt} {Radio.Listening.retry attempt}"
  for cap in [0:9] do
    for bytes in [0:33] do
      let (skip,keep) := Radio.History.retain cap bytes
      IO.println s!"h {cap} {bytes} {skip} {keep}"
  for duration in [0,1,15,86400] do
    for now in [99,100,101,114,115,86500] do
      for last in [0,1,99,100,101] do
        let ready := Radio.History.due 100 duration now last
        IO.println s!"j {duration} {now} {last} {ready}"
  for status in [0:8] do
    IO.println s!"m {status} {Radio.History.command status}"
  for running in [false,true] do
    for i in [0:10] do
      let r := Radio.Delivery.chosenRate [7999,8000,768000,2048000,50000000,61440000,64000000,64000001] i running
      IO.println s!"s {i} {running} {r.getD 0}"
    for target in [0:34] do
      for selected in [0:34] do
        let stop := Radio.Delivery.blocks target selected running
        IO.println s!"b {target} {selected} {running} {stop}"
  let cap : Nat := 2097152
  let top : Nat := 2^64-1
  for w in [0,1,2,3,cap-1,cap,cap+1,cap+2,2*cap-2,2*cap,2*cap+1,3*cap+113,top-1,top] do
    for c in [0,2,cap-2,cap,cap+2,2*cap-2,w/2*2,(w-400)/2*2,(w-cap-23)/2*2] do
      if c ≤ w then
        for k in [0,1,3,64,2048,cap/2-1,cap/2,cap,top] do
          IO.println s!"r {c} {w} {k} {firstByte c w} {next c w k} {offset c w} {front c w k} {back c w k}"
  for h in [24000000,24000001,24244999,24245000,24245001,99900000,1765999999,1766000000] do
    IO.println s!"i {h} {center h} {shift h}"
  for (m, id) in Radio.Bindings.receiverModes.zipIdx do
    for bw in [50,101,2700,180000,350000,bandwidth m] do
      let (l, r) := radii m bw
      for rate in ([8001,48000,48001,1024000,50000000,61440000] : List Int) do
        let lo : Int := l - rate/2
        let hi : Int := rate/2 - r
        let base : Int := 99900000
        for hz in [0,1,base+lo-1,base+lo,base+lo+1,base,base+hi-1,base+hi,base+hi+1,2^64-2,2^64-1] do
          for can in [true,false] do
            let (ok,s) := select ⟨base,-13⟩ hz rate l r can
            IO.println s!"t {id} {bw} {rate} {base} {hz} {can} {ok} {s.center} {s.offset}"
