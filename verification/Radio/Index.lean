import Radio.Flow

namespace Radio.Flow

/- The original predicate follows an edge with a linear list lookup.
   Check a compact index once per certificate, then look up each flag
   by bit number. The exporter supplies the proposed index. Both its
   length and every bit are checked in Lean. -/
def pack {α : Type} (f : α → Bool) : List α → Nat
  | [] => 0
  | x :: xs => 2 * pack f xs + (f x).toNat

def flag (n bits i : Nat) : Option Bool :=
  if i < n then some (bits.testBit i) else none

theorem packFlag {α : Type} (f : α → Bool) (xs : List α) (i : Nat) :
    flag xs.length (pack f xs) i = (xs[i]?).map f := by
  induction xs generalizing i with
  | nil => simp [flag]
  | cons x xs ih =>
    cases i with
    | zero =>
      simp only [flag, pack, List.length_cons, Nat.zero_lt_succ, if_true,
        List.getElem?_cons_zero, Option.map_some, Nat.testBit_zero]
      cases f x <;> simp <;> omega
    | succ i =>
      have div : (2 * pack f xs + (f x).toNat) / 2 = pack f xs := by
        cases f x <;> simp <;> omega
      simp only [flag, pack, List.length_cons, Nat.succ_lt_succ_iff,
        Nat.testBit_succ, div, List.getElem?_cons_succ]
      exact ih i

def graphCheck (g : Graph) (n bits : Nat) : Bool :=
  (g.length == n && pack Block.cleanup g == bits) &&
  ((flag n bits 0 == some false) && g.all fun b =>
    !(b.cleanup && b.returns) && b.normal.all (fun j => flag n bits j == some b.cleanup) &&
      b.unwind.all (fun j => flag n bits j == some true))

theorem graphIndex (g : Graph) (n bits : Nat) (h : graphCheck g n bits = true) :
    valid g = true := by
  unfold graphCheck at h
  obtain ⟨index, checked⟩ := Bool.and_eq_true_iff.mp h
  simp only [Bool.and_eq_true_iff, beq_iff_eq] at index
  obtain ⟨rfl, rfl⟩ := index
  simpa only [valid, targets, packFlag] using checked

def siteCheck (g : Sites) (n bits : Nat) : Bool :=
  (g.length == n && pack Site.before g == bits) &&
  ((flag n bits 0 == some true) && g.any Site.gate && g.any Site.protectedOp &&
    g.all fun b => !b.before || (!b.protectedOp &&
      (b.gate || b.edges.all fun j => flag n bits j == some true)))

theorem siteIndex (g : Sites) (n bits : Nat) (h : siteCheck g n bits = true) :
    guarded g = true := by
  unfold siteCheck at h
  obtain ⟨index, checked⟩ := Bool.and_eq_true_iff.mp h
  simp only [Bool.and_eq_true_iff, beq_iff_eq] at index
  obtain ⟨rfl, rfl⟩ := index
  simpa only [guarded, packFlag] using checked
end Radio.Flow
