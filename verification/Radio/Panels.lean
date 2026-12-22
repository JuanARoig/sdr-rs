import Radio.Live

namespace Radio.Panels
open Radio.Tables

/- Integer model of divider position, in hundredths of the available height.
   The axis and band plan occupy separate rows. -/
def split (requested : Nat) := min SPLIT_MAX_PERCENT (max SPLIT_MIN_PERCENT requested)

theorem bothPanes (requested : Nat) :
    10 ≤ split requested ∧ 10 ≤ 100 - split requested := by
  unfold split SPLIT_MIN_PERCENT SPLIT_MAX_PERCENT
  omega

theorem splitStable (position : Nat) : split (split position) = split position := by
  unfold split
  omega

def visible (upper pointerBelow : Bool) := upper || pointerBelow

theorem hoverOnly (upper below : Bool) :
    visible upper below = false ↔ upper = false ∧ below = false := by
  cases upper <;> cases below <;> decide

/- One unsigned byte per stored FFT bin. Zero denotes an empty history row. -/
def packed (quartersAboveFloor : Nat) := min 254 ((quartersAboveFloor + 1) / 3) + 1

theorem historyByte (q : Nat) : 0 < packed q ∧ packed q < 256 := by
  unfold packed
  omega

theorem nearestHistoryLevel {q : Nat} (inRange : q ≤ 762) :
    let restored := 3 * (packed q - 1)
    restored ≤ q + 1 ∧ q ≤ restored + 1 := by
  unfold packed
  omega

theorem previewOffset {pixel count band : Nat} (active : pixel < count)
    (valid : band < AVHRR_BANDS) :
    pixel * AVHRR_BANDS + band < count * AVHRR_BANDS := by
  unfold AVHRR_BANDS at *
  omega

theorem composite221 : [1,1,0].all (fun i : Nat => i < AVHRR_BANDS) = true := by decide

theorem layoutBound {depth commands : Nat} (d : depth < LAYOUT_DEPTH)
    (n : commands ≤ MAX_CONTROLS) : depth + 1 ≤ 12 ∧ commands ≤ 1024 := by
  unfold LAYOUT_DEPTH at d
  unfold MAX_CONTROLS at n
  omega

/- The only fallback is an unambiguous device when no identity was supplied. -/
def useSingle (specified : Bool) (count : Nat) := !specified && count == 1

theorem noStaleFallback (count : Nat) : useSingle true count = false := by rfl

theorem noAmbiguousFallback {count : Nat} (many : count > 1) :
    useSingle false count = false := by
  simp [useSingle]
  omega

/- A prepared set includes all four destinations and the audio rate. A failed
   preparation preserves the entire old set, including listening sockets. -/
def commit {α : Type} (old : α) (prepared : Option α) : α := prepared.getD old
theorem failedChange {α : Type} (old : α) : commit old none = old := rfl
theorem completeChange {α : Type} (old new : α) : commit old (some new) = new := rfl

theorem rawMonitor : AUDIO_RATE = 48000 := by decide

theorem fmScaling {width : Nat} (positive : 1 < width) (bounded : width ≤ 350000) :
    0 < width / 2 ∧ width / 2 ≤ 175000 := by omega

theorem stages {amp pre : Nat} (a : amp ≤ 1) (p : pre ≤ 1) :
    amp + 2 * pre < 4 ∧ (amp + 2 * pre) % 2 = amp ∧
    (amp + 2 * pre) / 2 = pre := by omega

def edgeGrab (width dial edge : Nat) (locked : Bool) :=
  !locked && decide (10 < width ∧ 5 < dial ∧ edge ≤ 5)

theorem narrowSafe (w d e : Nat) (locked : Bool) (h : w ≤ 10 ∨ d ≤ 5 ∨ locked = true) :
    edgeGrab w d e locked = false := by
  cases locked <;> simp [edgeGrab] at * <;> omega

def viewport (requested bound : Int) := min bound (max (-bound) requested)
theorem panConserved (center requested bound : Int) (h : 0 ≤ bound) :
    let view := viewport requested bound
    (-bound) ≤ view ∧ view ≤ bound ∧ center + (requested - view) + view = center + requested := by
  unfold viewport
  omega

inductive RigEvent where | stop | disconnect | start
def stopped (prior : Bool) : RigEvent → Bool
  | .stop => true
  | .disconnect => prior
  | .start => false

theorem stopPersists (prior : Bool) : stopped (stopped prior .stop) .disconnect = true := rfl

end Radio.Panels
