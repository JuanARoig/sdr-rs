import Std

/- Instructions are abstracted to Rust MIR basic block exits. A missing unwind
   successor (continue, abort, terminate) exits this function immediately. -/
namespace Radio.Flow

structure Block where
  cleanup : Bool
  returns : Bool
  normal : List Nat
  unwind : List Nat

abbrev Graph := List Block

def targets (g : Graph) (kind : Bool) (xs : List Nat) : Bool :=
  xs.all fun i => ((g[i]?).map Block.cleanup == some kind)

def valid (g : Graph) : Bool :=
  ((g[0]?).map Block.cleanup == some false) &&
  g.all fun b => (!(b.cleanup && b.returns) &&
    targets g b.cleanup b.normal && targets g true b.unwind)

theorem target {g : Graph} {kind : Bool} {xs : List Nat} {i : Nat}
    (h : targets g kind xs = true) (hi : i ∈ xs) :
    ∃ b, g[i]? = some b ∧ b.cleanup = kind := by
  have e := List.all_eq_true.mp h i hi
  cases hx : g[i]? with
  | none => simp [hx] at e
  | some b => exact ⟨b, rfl, by simpa [hx] using e⟩

theorem localRule {g : Graph} {b : Block} (h : valid g = true) (hb : b ∈ g) :
    (b.cleanup = true → b.returns = false) ∧
    targets g b.cleanup b.normal = true ∧ targets g true b.unwind = true := by
  have u := List.all_eq_true.mp (Bool.and_eq_true_iff.mp h).2 b hb
  simp only [Bool.and_eq_true_iff] at u
  exact ⟨fun hc => by simpa [hc] using u.1.1, u.1.2, u.2⟩

/-- Any finite continuation after an explicit unwind, even with nested unwinds. -/
inductive AfterUnwind (g : Graph) : Nat → Prop
  | start {b : Block} {j} (mem : b ∈ g) (edge : j ∈ b.unwind) : AfterUnwind g j
  | step {i j} {b : Block} (prev : AfterUnwind g i) (atBlock : g[i]? = some b)
      (edge : j ∈ b.normal ∨ j ∈ b.unwind) : AfterUnwind g j

theorem isolated {g : Graph} (h : valid g = true) {i : Nat} (p : AfterUnwind g i) :
    ∃ b, g[i]? = some b ∧ b.cleanup = true ∧ b.returns = false := by
  suffices ∃ b, g[i]? = some b ∧ b.cleanup = true by
    obtain ⟨b, hb, c⟩ := this
    exact ⟨b, hb, c, (localRule h (List.mem_of_getElem? hb)).1 c⟩
  induction p with
  | start mem edge => exact target (localRule h mem).2.2 edge
  | step _ atBlock edge ih =>
    obtain ⟨b, hb, c⟩ := ih
    rw [atBlock] at hb
    cases hb
    have u := localRule h (List.mem_of_getElem? atBlock)
    rcases edge with e|e
    · exact target (c ▸ u.2.1) e
    · exact target u.2.2 e

/-- An inductive invariant for paths from entry that have not visited a
    designated gate. A gate and a protected operation cannot be the same node. -/
structure Site where
  gate : Bool
  protectedOp : Bool
  before : Bool
  edges : List Nat

abbrev Sites := List Site

def guarded (g : Sites) : Bool :=
  ((g[0]?).map Site.before == some true) && g.any Site.gate && g.any Site.protectedOp &&
  g.all fun b => !b.before || (!b.protectedOp &&
    (b.gate || b.edges.all fun j => (g[j]?).map Site.before == some true))

inductive Avoiding (g : Sites) : Nat → Prop
  | entry : Avoiding g 0
  | next {i j} {b : Site} (prev : Avoiding g i) (atBlock : g[i]? = some b)
      (skip : b.gate = false) (edge : j ∈ b.edges) : Avoiding g j

theorem dominates {g : Sites} (h : guarded g = true)
    {i : Nat} (p : Avoiding g i) {b : Site} (atBlock : g[i]? = some b) :
    b.protectedOp = false := by
  simp only [guarded, Bool.and_eq_true_iff] at h
  have rule := List.all_eq_true.mp h.2
  have reach : b.before = true := by
    induction p generalizing b with
    | entry => simpa [atBlock] using h.1.1.1
    | next prev loc skip edge ih =>
      have t := rule _ (List.mem_of_getElem? loc)
      simp only [ih loc, skip, Bool.not_true, Bool.false_or, Bool.and_eq_true_iff] at t
      simpa [atBlock] using List.all_eq_true.mp t.2 _ edge
  have last := rule b (List.mem_of_getElem? atBlock)
  simp [reach] at last
  exact last.1
end Radio.Flow
