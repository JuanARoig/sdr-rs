import Radio.Delivery
import Radio.Operation
import Radio.Bindings
open Radio.Tables Radio.Tuning Radio.Operation Radio.Ipad

def main : IO Unit := do
  for running in [false,true] do
    for i in [0:10] do
      let r := Radio.Delivery.chosenRate [7999,8000,768000,2048000,50000000,61000000,61440000,61440001] i running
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
