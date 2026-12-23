import Radio.ReceiverTools
import Radio.Listening
import Radio.History
import Radio.Delivery
import Radio.Operation
import Radio.Bindings
open Radio.Tables Radio.Tuning Radio.Operation Radio.Ipad

open Radio.ReceiverTools
def main : IO Unit := do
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
