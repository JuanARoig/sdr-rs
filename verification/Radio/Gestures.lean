import Radio.Panels
import Radio.Bindings

namespace Radio.Gestures

inductive Target where
  | sidebar | plot | scale | field
  deriving DecidableEq

def step (target : Target) (typing : Bool) (old next : Nat) :=
  if target = .plot ∧ !typing then next else old

theorem sidebarOwnsPress (typing : Bool) (old next : Nat) :
    step .sidebar typing old next = old := by simp [step]

theorem keyboardFocus (t : Target) (old next : Nat) :
    step t true old next = old := by simp [step]

def snap (hz interval : Nat) :=
  let n := max 1 interval
  ((hz + n / 2) / n) * n

theorem onGrid (hz interval : Nat) :
    snap hz interval % (max 1 interval) = 0 := by simp [snap]

def drag (origin : Nat) (offset : Int) (grid : Nat) :=
  snap (Int.toNat (Int.ofNat origin + offset)) grid

theorem sameAbsolute (c₁ c₂ : Nat) (a b : Int) (grid : Nat)
    (h : Int.ofNat c₁ + a = Int.ofNat c₂ + b) :
    drag c₁ a grid = drag c₂ b grid := by simp only [drag, h]

def repaint (origin : Nat) (offset : Int) (grid : Nat) : Nat → Nat → Nat
  | 0, previous => previous
  | n+1, _ => repaint origin offset grid n (drag origin offset grid)

theorem stationary (c : Nat) (o : Int) (g frames prior : Nat) :
    repaint c o g (frames + 1) prior = drag c o g := by
  induction frames generalizing prior with
  | zero => rfl
  | succ n ih => exact ih (drag c o g)

def editWidth (stored : Nat) (input : Option Nat) := input.getD stored

theorem displayOnly (stored : Nat) : editWidth stored none = stored := rfl

theorem thresholdRange (db : Int) (lo : -150 ≤ db) (hi : db ≤ 0) :
    min 0 (max (-150) db) = db := by omega

example : drag 99900220 87000 1000 = 99987000 := by decide

open Radio.Tables Radio.Bindings

/-- Zero requests the mode default. Invalid explicit widths are rejected. -/
def channelWidth (m : Mode) (w : Nat) : Option Nat :=
  if w = 0 then some (bandwidth m)
  else if minBandwidth m ≤ w ∧ w ≤ maxBandwidth m then some w else none

theorem resetWidth (m : Mode) : channelWidth m 0 = some (bandwidth m) := by
  simp [channelWidth]

theorem allowedWidth (m : Mode) (w v : Nat) (ok : channelWidth m w = some v) :
    minBandwidth m ≤ v ∧ v ≤ maxBandwidth m := by
  have a := defaultsFit m
  have b := maximumFits m
  unfold channelWidth at ok
  split at ok
  · simp only [Option.some.injEq] at ok
    omega
  · split at ok
    · simp only [Option.some.injEq] at ok
      omega
    · contradiction

/-- The carrier stays fixed. A symmetric filter moves both edges. -/
def resized (m : Mode) (start : Nat) (outward : Int) : Nat :=
  let step := if m = .USB ∨ m = .LSB then outward else 2 * outward
  min (maxBandwidth m) (max (minBandwidth m) ((start : Int) + step).toNat)

theorem resizeAccepted (m : Mode) (w : Nat) (d : Int) :
    channelWidth m (resized m w d) = some (resized m w d) := by
  have a := defaultsFit m
  have b := maximumFits m
  have bound : minBandwidth m ≤ resized m w d ∧ resized m w d ≤ maxBandwidth m := by
    unfold resized
    dsimp only
    omega
  have positive : resized m w d ≠ 0 := by omega
  simp only [channelWidth, if_neg positive, if_pos bound]

theorem noMotion (m : Mode) (w : Nat)
    (low : minBandwidth m ≤ w) (high : w ≤ maxBandwidth m) :
    resized m w 0 = w := by
  simp [resized]
  omega

/-- With the same grip, an outward drag cannot narrow the passband.
    Clamping cannot amplify motion beyond the two moving edges. -/
theorem resizeMotion (m : Mode) (w : Nat) (a b : Int) (h : a ≤ b) :
    resized m w a ≤ resized m w b ∧
    (resized m w b : Int) - (resized m w a : Int) ≤ 2 * (b - a) := by
  unfold resized
  dsimp only
  split <;> omega

theorem wfmReverse :
    resized .WFM 214000 (-62000) = 90000 ∧
    resized .WFM 90000 62000 = 214000 := by decide

end Radio.Gestures
