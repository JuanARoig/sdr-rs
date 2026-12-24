import Radio.ReceiverTools
import Radio.Tuning

namespace Radio.ReceiverState

/-- Local dial, keyboard, plot, bookmark and scan actions share the tuning gate.
    Remote control is a separate input. -/
def canTune (source : Nat) (locked scanning reconnecting : Bool) : Bool :=
  (source == 0 || decide (source ≥ 3)) && !locked && !scanning && !reconnecting

def applyLocal (current : Tuning.State) (locked : Bool)
    (edits : List Tuning.State) : Tuning.State :=
  edits.foldl (fun s edit => if locked then s else edit) current

theorem lockedSequence (s : Tuning.State) (xs : List Tuning.State) :
    applyLocal s true xs = s := by
  induction xs with
  | nil => rfl
  | cons _ _ ih => exact ih

theorem lockedSource (src : Nat) (a b : Bool) : canTune src true a b = false := by
  simp [canTune]

/-- One sweep in traversal order, including wraparound. FFT peaks do not
    override an exclusion. When nothing is detected, dwell on the first
    eligible candidate. -/
def sweep (order : List Nat) (avoid : List Nat) (detected : Nat → Bool) :=
  let eligible := order.filter (fun f => !avoid.contains f)
  (eligible.find? detected).orElse (fun _ => eligible.head?)

theorem excluded (order avoid : List Nat) (d : Nat → Bool) (f : Nat)
    (h : sweep order avoid d = some f) : f ∉ avoid := by
  let ok := order.filter (fun k => !avoid.contains k)
  have mem : f ∈ ok := by
    change (ok.find? d).orElse (fun _ => ok.head?) = some f at h
    cases e : ok.find? d with
    | some a =>
      simp [e] at h
      subst a
      exact List.mem_of_find?_eq_some e
    | none =>
      simp [e] at h
      exact List.mem_of_mem_head? h
  simpa using (List.mem_filter.mp mem).2

theorem nextSweep (f : Nat) (xs : List Nat) (d : Nat → Bool) (hd : d f = true) :
    sweep (f :: xs) [] d = some f := by simp [sweep, hd]

/-- A recorded center is fixed. The offset can be negative. -/
def restore (c hz rate left right : Int) :=
  Tuning.select ⟨c, 0⟩ hz rate left right false

theorem recordedStation (c hz r l u : Int) (inside : l - r / 2 ≤ hz - c ∧ hz - c ≤ r / 2 - u) :
    restore c hz r l u = (true, ⟨c, hz - c⟩) ∧ c + (hz - c) = hz := by
  have h : ¬ (r / 2 - u < l - r / 2) := by omega
  simp [restore, Tuning.select, h, inside.1, inside.2]
  <;> omega

theorem fixedCapture (c hz r l u : Int) : (restore c hz r l u).2.center = c := by
  unfold restore Tuning.select
  simp only
  split <;> simp_all <;> split <;> simp_all

structure Playback where
  delay : Nat
  paused : Bool
  preview : Bool
  deriving DecidableEq, Repr

def seek (cap ms : Nat) (paused preview : Bool) : Playback :=
  let lag := min cap ms
  ⟨lag, paused, preview && (paused || decide (lag > 0))⟩

def advance (cap elapsed : Nat) (s : Playback) : Playback :=
  if s.paused then {s with delay := min cap (s.delay + elapsed)} else s

theorem liveClearsPreview (cap : Nat) (iq : Bool) :
    seek cap 0 false iq = ⟨0, false, false⟩ := by simp [seek]

theorem resumePreview (cap ms dt : Nat) (hc : 0 < cap) (hm : 0 < ms) :
    let p := advance cap dt (seek cap ms true true)
    p.delay ≤ cap ∧ seek cap p.delay false p.preview = ⟨p.delay, false, true⟩ := by
  simp [advance, seek]
  <;> omega

theorem runningStable (cap ms dt : Nat) (iq : Bool) :
    advance cap dt (seek cap ms false iq) = seek cap ms false iq := by rfl

/-- Split after a full part and count only complete, successfully written
    frames. Zero disables splitting. A failed open accepts no frames. -/
def room (limit used pending : Nat) :=
  if limit = 0 then pending else ReceiverTools.writeNow limit used pending

def batch (limit used pending : Nat) (opened : Bool) (successful : Nat) :=
  let rotate := decide (limit ≠ 0 ∧ used = limit ∧ 0 < pending)
  let free := if rotate then if opened then room limit 0 pending else 0
              else room limit used pending
  let n := min free successful
  (n, pending - n)

theorem failedRotation (l n k : Nat) (hl : 0 < l) :
    batch l l n false k = (0, n) := by
  cases n <;> simp [batch, room, ReceiverTools.writeNow, Nat.ne_of_gt hl]

theorem partialWrite (l u n k : Nat) (opened : Bool) :
    let b := batch l u n opened k
    b.1 ≤ k ∧ b.1 + b.2 = n ∧ (0 < l → b.1 ≤ l) := by
  simp only [batch, room, ReceiverTools.writeNow, decide_eq_true_eq]
  repeat' first | omega | split

theorem beforeBoundary (l u n k : Nat) (opened : Bool) (h : u < l) :
    u + (batch l u n opened k).1 ≤ l := by
  simp [batch, room, ReceiverTools.writeNow, Nat.ne_of_lt h, Nat.ne_of_gt (Nat.zero_lt_of_lt h)]
  <;> omega

/-- Each interrupted session has a finite retry budget. Cancel and the first
    successful USB read clear both the deadline and the attempt counter. -/
def recover (enabled received : Bool) (attempt : Nat) (reset : Bool) :=
  let wait := ReceiverTools.schedule enabled received attempt
  if reset then (0, 0) else (if wait > 0 then attempt + 1 else attempt, wait)

def retryDue (wait elapsed : Nat) (foreground : Bool) :=
  foreground && decide (0 < wait ∧ wait ≤ elapsed)

theorem cancelled (en rx : Bool) (a t : Nat) (fg : Bool) :
    recover en rx a true = (0, 0) ∧ retryDue (recover en rx a true).2 t fg = false := by
  simp [recover, retryDue]

theorem noBackgroundRetry (w t : Nat) : retryDue w t false = false := by rfl

theorem attemptsBounded (en rx reset : Bool) (a : Nat) (h : a ≤ 8) :
    (recover en rx a reset).1 ≤ 8 ∧ (recover en rx a reset).2 ≤ 16 := by
  have := ReceiverTools.bounded en rx a
  by_cases he : a = 8
  · simp [he, recover, ReceiverTools.finite en rx 8 (by decide)]
    <;> split <;> simp
  · unfold recover
    simp only
    split <;> simp only <;> first | omega | split <;> omega

/-- Millidecibels. Inputs to the smoothing and clipping stages have already
    been converted from FFT power to dB. -/
def smooth (previous observed : Int) := (4 * previous + observed) / 5
def threshold (density bandwidth : Int) :=
  max (-119000) (min 0 (density + bandwidth + 8000))

theorem smoothBetween (a b : Int) :
    min a b ≤ smooth a b ∧ smooth a b ≤ max a b := by unfold smooth; omega
theorem gateBounds (a b : Int) : -119000 ≤ threshold a b ∧ threshold a b ≤ 0 := by
  unfold threshold; omega
theorem widerGate (a b c : Int) (h : b ≤ c) : threshold a b ≤ threshold a c := by
  unfold threshold; omega

/-- Apply the signed correction to the existing crystal calibration.
    Division uses the magnitude so half-ppm ties go away from zero. -/
def correction (ref measured old : Int) : Option Int :=
  let delta := (ref - measured) * (1000000 + old)
  let rounded := ((delta.natAbs : Int) + measured / 2) / measured
  let ppm := old + if delta < 0 then -rounded else rounded
  if 0 < ref ∧ 0 < measured ∧ -488 ≤ ppm ∧ ppm ≤ 488 then some ppm else none

theorem safeCalibration (r m old x : Int) (h : correction r m old = some x) :
    0 < r ∧ 0 < m ∧ -488 ≤ x ∧ x ≤ 488 := by
  simp only [correction] at h
  split at h <;> simp_all <;> omega

theorem unchanged (m old : Int) (hm : 0 < m) (lo : -488 ≤ old) (hi : old ≤ 488) :
    correction m m old = some old := by
  have hs : m / 2 / m = 0 := Int.ediv_eq_zero_of_lt (by omega) (by omega)
  simp [correction, hs, hm, lo, hi]

end Radio.ReceiverState
