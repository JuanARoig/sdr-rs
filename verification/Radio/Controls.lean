import Radio.Channels

namespace Radio.Controls
open Radio.Tables

/- The mode constants and IF rows are extracted from src/source.rs. A stage
   with AGC enabled must not also receive a manual gain command. -/
inductive Gain where
  | sensitivity (db : Nat)
  | linearity (db : Nat)
  | manual (lna mixer : Option Nat) (vga : Nat)
  deriving DecidableEq

def stage (automatic : Bool) (value : Nat) := if automatic then none else some value

def gain (mode s l a b v : Nat) (x y : Bool) : Option Gain :=
  if mode = SENSITIVE then some (.sensitivity s)
  else if mode = LINEAR then some (.linearity l)
  else if mode = MANUAL then some (.manual (stage x a) (stage y b) v)
  else none

theorem wireModes : SENSITIVE = 0 ∧ LINEAR = 1 ∧ MANUAL = 2 := by decide +kernel

theorem sensitive (s l a b v : Nat) (x y : Bool) :
    gain 0 s l a b v x y = some (.sensitivity s) := rfl

theorem linear (s l a b v : Nat) (x y : Bool) :
    gain 1 s l a b v x y = some (.linearity l) := rfl

theorem manual (s l a b v : Nat) (x y : Bool) :
    gain 2 s l a b v x y = some (.manual (stage x a) (stage y b) v) := rfl

theorem independentAgc (s l a b v : Nat) :
    gain 2 s l a b v true false = some (.manual none (some b) v) ∧
    gain 2 s l a b v false true = some (.manual (some a) none v) ∧
    gain 2 s l a b v true true = some (.manual none none v) := by
  exact ⟨rfl,rfl,rfl⟩

def validIf (row : Nat × Nat × Nat × Nat) : Bool :=
  let (freq, bw, adc, output) := row
  [450,1620,2048].contains freq && 0 < bw && bw ≤ adc / 1000 &&
    adc ≥ 2000000 && adc ≤ 10000000 && output ≥ 500000 &&
    output ≤ 2000000 && adc % output == 0

theorem lowIfTable : lowIf.length = 6 ∧ lowIf.all validIf = true ∧
    lowIf.map (fun row => row.2.2.2) = [2000000,2000000,2000000,1000000,500000,500000] :=
  by decide +kernel

theorem lowIfIndex {id : Nat} (valid : 1 ≤ id ∧ id ≤ 6) :
    id - 1 < lowIf.length ∧ id - 1 + 1 = id := by
  have := lowIfTable.1
  omega

theorem agcFits {point : Int} {threshold : Nat}
    (setPoint : -60 ≤ point ∧ point ≤ -20) (level : threshold ≤ 100) :
    -2^31 ≤ point ∧ point < 2^31 ∧ threshold < 2^16 := by omega

/- Restoring a profile copies the settings, leaving the current dial and
   device identity intact. Power requires fresh confirmation. -/
structure Receiver (α : Type) where
  dial : Nat
  device : String
  bias : Bool
  settings : α

def restore {α : Type} (now saved : Receiver α) : Receiver α :=
  { now with bias := false, settings := saved.settings }

theorem profileScope {α : Type} (now saved : Receiver α) :
    (restore now saved).dial = now.dial ∧ (restore now saved).device = now.device ∧
    (restore now saved).bias = false ∧ (restore now saved).settings = saved.settings :=
  ⟨rfl, rfl, rfl, rfl⟩

def plugins {α : Type} (approved : Bool) (xs : List (Bool × α)) : List α :=
  if approved then (xs.filter Prod.fst).map Prod.snd else []

theorem consent {α : Type} (xs : List (Bool × α)) : plugins false xs = [] := rfl
theorem enabledOnly {α : Type} (xs : List (Bool × α)) (p : α) :
    p ∈ plugins true xs ↔ (true, p) ∈ xs := by
  simp [plugins, List.mem_map, List.mem_filter, Prod.exists]
theorem disabledSkipped {α : Type} (xs : List (Bool × α)) (p : α) :
    plugins true ((false,p) :: xs) = plugins true xs := by simp [plugins]

theorem auxiliaryIndex {α : Type} (xs : List α) (v : α) :
    (xs ++ [v]).length = xs.length + 1 ∧ (xs ++ [v])[xs.length]? = some v := by
  simp

theorem auxiliaryIsolation {α : Type} (xs : List α) (v : α) (i : Nat) (hi : i < xs.length) :
    (xs ++ [v])[i]? = xs[i]? := List.getElem?_append_left hi

/- A stream is keyed by a stable slot. Validation or open failure has no
   effect on the old output, even when editing the same listener. -/
inductive Change (α : Type) where
  | stop
  | failed
  | ready (v : α)

def commit {α : Type} (xs : Nat → Option α) (slot : Nat) (cmd : Change α) (i : Nat) :=
  if i ≠ slot then xs i else
    match cmd with
    | .failed => xs i
    | .stop => none
    | .ready v => some v

theorem unchangedOnFailure {α : Type} (xs : Nat → Option α) (slot : Nat) :
    commit xs slot .failed = xs := by funext i; simp [commit]

theorem independentOutput {α : Type} (xs : Nat → Option α) (slot i : Nat)
    (cmd : Change α) (other : i ≠ slot) : commit xs slot cmd i = xs i := by
  simp [commit, other]

theorem stopOutput {α : Type} (xs : Nat → Option α) (slot : Nat) :
    commit xs slot .stop slot = none := by simp [commit]

theorem startOutput {α : Type} (xs : Nat → Option α) (slot : Nat) (v : α) :
    commit xs slot (.ready v) slot = some v := by simp [commit]

theorem recorderSlot {n slot : Nat} (bounded : slot ≤ n) :
    slot = 0 ∨ (slot - 1 < n ∧ slot - 1 + 1 = slot) := by omega

theorem supportedRate {lo hi preferred : Nat} (listed : lo ≤ preferred ∧ preferred ≤ hi)
    (limits : 8000 ≤ lo ∧ hi ≤ 768000) (phase : Nat) (h : phase < 48000) :
    8000 ≤ preferred ∧ preferred ≤ 768000 ∧ phase + preferred < 2^32 := by omega

theorem speakerClock {rate start frames count rest : Nat}
    (h : Clock.Run 48000 rate start frames count rest) :
    count = (start + frames * rate) / 48000 ∧ rest = (start + frames * rate) % 48000 :=
  Clock.driftFree h

theorem bulkPartition {α : Type} (selected : α → Bool) (xs : List α) :
    (xs.filter selected).length + (xs.filter (fun x => !(selected x))).length = xs.length := by
  induction xs with
  | nil => rfl
  | cons a xs ih =>
    cases h : selected a <;> simp [List.filter, h] <;> omega

theorem moveConserves {α : Type} (selected : α → Bool) (src dst : List α) :
    (dst ++ src.filter selected).length + (src.filter (fun x => !(selected x))).length =
      dst.length + src.length := by
  rw [List.length_append, Nat.add_assoc, bulkPartition]

theorem removedAbsent {α : Type} (selected : α → Bool) (xs : List α) (x : α)
    (chosen : selected x = true) : x ∉ xs.filter (fun a => !(selected a)) := by
  simp [chosen]

end Radio.Controls
