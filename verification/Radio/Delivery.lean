import Radio.Tables

namespace Radio.Delivery
open Radio.Tables

def chosenRate (rates : List Nat) (index : Nat) (running : Bool) : Option Nat :=
  if running then none else
    match rates[index]? with
    | some r => if 8000 ≤ r ∧ r ≤ MAX_IQ_RATE then some r else none
    | none => none

theorem liveRateLocked (rates : List Nat) (i : Nat) :
    chosenRate rates i true = none := rfl

theorem advertisedRate (rates : List Nat) (i rate : Nat) (running : Bool)
    (h : chosenRate rates i running = some rate) :
    running = false ∧ rates[i]? = some rate ∧ 8000 ≤ rate ∧ rate ≤ MAX_IQ_RATE := by
  cases running <;> simp [chosenRate] at h
  cases hx : rates[i]? with
  | none => simp [hx] at h
  | some r =>
    rw [hx] at h
    by_cases bounds : 8000 ≤ r ∧ r ≤ MAX_IQ_RATE
    · simp [bounds] at h
      subst rate
      simp [bounds]
    · simp [bounds] at h

def plutoFilter (rate : Nat) (requested : Option Nat) :=
  min (requested.getD rate) MAX_BANDWIDTH

theorem filterBound (rate : Nat) (requested : Option Nat) :
    plutoFilter rate requested ≤ MAX_BANDWIDTH := Nat.min_le_right _ _

theorem plutoTop : MAX_IQ_RATE = 64000000 ∧ 61440000 ≤ MAX_IQ_RATE ∧
    plutoFilter 61440000 none = 52000000 := by decide +kernel

theorem autoFilter (r : Nat) (h : r ≤ MAX_BANDWIDTH) : plutoFilter r none = r :=
  Nat.min_eq_left h

-- Target zero is I/Q. Selected zero means the mix. Audio IDs start at one.
def blocks (target selected : Nat) (waiting : Bool) :=
  waiting && decide (target = 0 ∨ selected = 0 ∨ target = selected)

theorem independent (a b : Nat) (ha : a ≠ 0) (hb : b ≠ 0) (h : a ≠ b) :
    blocks a b true = false := by simp [blocks,ha,hb,h]

theorem ready (a b : Nat) : blocks a b false = false := rfl
theorem baseband (channel : Nat) : blocks 0 channel true = true := by simp [blocks]
theorem waitingMix (id : Nat) : blocks id 0 true = true := by simp [blocks]
theorem ownReturn (id : Nat) : blocks id id true = true := by simp [blocks]

def commit (old draft : α) (accepted : Bool) := if accepted then draft else old
theorem cancel (old draft : α) : commit old draft false = old := rfl
theorem applyDraft (old draft : α) : commit old draft true = draft := rfl

theorem capacity : MAX_INSTANCES + 1 = MAX_RETURNS ∧ MAX_RETURNS * 2 ≤ 66 := by
  decide +kernel

theorem stablePanelOrder (front rest : List Nat) (a b : Nat) :
    List.Perm (front ++ a :: b :: rest) (front ++ b :: a :: rest) := by
  exact List.Perm.append_left _ (List.Perm.swap b a rest)

theorem separateClocks (seconds : Nat) :
    192000 * seconds = 4 * (AUDIO_RATE * seconds) := by
  unfold AUDIO_RATE
  omega

-- A recording of a return must never contain the local monitor fallback.
def recordBlock (missing : Bool) (frames : List Int) : List Int :=
  if missing then List.replicate frames.length 0 else frames

theorem continuous (missing : Bool) (frames : List Int) :
    (recordBlock missing frames).length = frames.length := by
  cases missing <;> simp [recordBlock]

theorem noLeak (frames : List Int) :
    ∀ x ∈ recordBlock true frames, x = 0 := by
  simp [recordBlock]

theorem healthyMix (x : Int) : x + (0 : Int) = x := by omega

theorem sddcClock (rate : Nat) (h : rate ≤ MAX_IQ_RATE) :
    rate * 2 ≤ 128000000 ∧ rate * 2 < 2^32 := by
  unfold MAX_IQ_RATE at h
  omega

theorem recorderAppend (items : List α) (newItem : α) :
    (items ++ [newItem]).length = items.length + 1 := by simp

end Radio.Delivery
