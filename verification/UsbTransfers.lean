import Radio.Receiver25

/-- Include both sides of the transfer boundary and the largest USB completion count. -/
def main : IO Unit := do
  for live in [false, true] do
    for ok in [false, true] do
      for i in [:8196] do
        let bytes := if i == 8195 then 4294967295 else i
        let accepted := Radio.Receiver25.publishes live ok bytes
        IO.println s!"{live.toNat} {ok.toNat} {bytes} {accepted.toNat}"
