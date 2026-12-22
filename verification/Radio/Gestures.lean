import Radio.Panels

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

end Radio.Gestures
