import Std

namespace Radio.Signals

/-- Zero length means all retained samples up to the selected end. -/
def clipFrames (frames back length : Nat) : Nat × Nat :=
  let stop := frames - back
  let count := if length = 0 then stop else min length stop
  (stop - count, count)

theorem clipBound (frames back length : Nat) :
    let p := clipFrames frames back length
    p.1 + p.2 = frames - back ∧ p.1 + p.2 ≤ frames := by
  simp only [clipFrames]
  split <;> omega

theorem expiredClip (f b l : Nat) (h : f ≤ b) : clipFrames f b l = (0,0) := by
  simp [clipFrames, Nat.sub_eq_zero_of_le h]

def ramp (old : Nat) (opened soft : Bool) :=
  if soft then if opened then min (old + 1) 240 else old - 1
  else if opened then 240 else 0

theorem rampBound (old : Nat) (o s : Bool) (h : old ≤ 240) : ramp old o s ≤ 240 := by
  cases o <;> cases s <;> simp [ramp] <;> omega

theorem noJump (old : Nat) (o : Bool) (h : old ≤ 240) :
    ramp old o true ≤ old+1 ∧ old ≤ ramp old o true + 1 := by
  cases o <;> simp [ramp] <;> omega

theorem hardMute (n : Nat) : ramp n false false = 0 := rfl

def threshold (db : Int) (opened hysteresis : Bool) :=
  db - (if opened && hysteresis then 3 else 0)

theorem hysteresisBand (db x : Int) (a : db-3 ≤ x) (b : x < db) :
    threshold db true true ≤ x ∧ x < threshold db false true := by
  simp [threshold, a, b]

def previous (pair : Nat × Nat) (locked : Bool) :=
  if locked then pair else (pair.2,pair.1)

theorem previousTwice (p : Nat × Nat) (locked : Bool) :
    previous (previous p locked) locked = p := by cases locked <;> rfl

def allowed (order temp saved : List Nat) :=
  order.find? fun hz => !(temp.contains hz || saved.contains hz)

theorem lockoutRespected (order temp saved : List Nat) (hz : Nat)
    (h : allowed order temp saved = some hz) : hz ∉ temp ∧ hz ∉ saved := by
  unfold allowed at h
  have ok := List.find?_some h
  simpa using ok

def nextDial (current : Nat) (held : Bool) (order temp saved : List Nat) :=
  if held then some current else allowed order temp saved

theorem holdDial (current : Nat) (order temp saved : List Nat) :
    nextDial current true order temp saved = some current := rfl

def weatherHz (i : Nat) := 162400000 + i * 25000

theorem weatherBand (i : Nat) (hi : i < 7) :
    162400000 ≤ weatherHz i ∧ weatherHz i ≤ 162550000 := by
  unfold weatherHz
  omega

def strongest (a b : Nat × Nat) := if a.2 < b.2 then b else a

theorem keepStrongest (a b : Nat × Nat) :
    (strongest a b).2 = max a.2 b.2 := by
  unfold strongest
  split <;> omega

def snap (dial peak : Int) (prominent : Bool) :=
  if prominent ∧ (peak - dial).natAbs ≤ 5000 then peak else dial

theorem snapRange (dial peak : Int) (prominent : Bool) :
    (snap dial peak prominent - dial).natAbs ≤ 5000 := by
  unfold snap
  split <;> omega

def duration (code : Nat) :=
  if code % 100 < 60 then some (code / 100 * 60 + code % 100) else none

theorem minuteCarry (h m : Nat) (hm : m < 60) :
    duration (h * 100 + m) = some (h * 60 + m) := by
  unfold duration
  split
  · congr 1; omega
  · omega

def confirmed (sameHeader : Bool) (ticks : Nat) :=
  sameHeader && decide (24000 ≤ ticks ∧ ticks < 960000)

theorem distinctCopies (s : Bool) (n : Nat) (h : confirmed s n) :
    s = true ∧ 24000 ≤ n ∧ n < 960000 := by
  simpa [confirmed] using h

/-- A complete 1090ES preamble followed by 112 Manchester pairs. -/
theorem airIndex (i : Nat) (h : i < 112) :
    16 + 2*i < 240 ∧ 17 + 2*i < 240 := by omega

theorem pairFresh (sample first : Nat) (_old : first ≤ sample)
    (fresh : sample - first ≤ 20000000) : sample ≤ first + 10 * 2000000 := by omega

/-- AIS class A/B position fields in a 168 bit frame. -/
theorem aisFields (i : Nat) (h : i = 50 ∨ i = 46) :
    i + 11 + 28 ≤ i + 39 ∧ i + 39 + 27 ≤ i + 66 ∧ i + 66 + 12 ≤ 168 := by omega

theorem packetBound (n : Nat) (h : n ≤ 4096) : n / 8 ≤ 512 := by omega

theorem rgbPair (y x row : Nat) (hy : y ≤ 238) (hx : x < 320) (hr : row < 2) :
    ((y + row) * 320 + x) * 3 + 2 < 230400 := by omega

theorem chartBound (x y : Nat) (hx : x < 240) (hy : y < 240) :
    y * 240 + x < 57600 := by omega

theorem splitAdvances (n : Nat) (h : n < 4294967295) :
    n < n + 1 ∧ n+1 ≤ 4294967295 := by omega

end Radio.Signals
