namespace Radio.ImportState

-- A present, empty table requests spectrum-only operation. Only legacy
-- profiles without a module table receive an enabled default receiver.
def enabled (explicitTable : Bool) (radios : List Bool) : List Bool :=
  match radios with
  | [] => [!explicitTable]
  | states => states

theorem explicitEmpty : enabled true [] = [false] := rfl
theorem legacy : enabled false [] = [true] := rfl
theorem keepStates (table first : Bool) (rest : List Bool) :
    enabled table (first :: rest) = first :: rest := rfl

theorem noFabricatedReceiver (radios : List Bool) :
    true ∈ enabled true radios ↔ true ∈ radios := by
  cases radios <;> simp [enabled]

def shifted (removed index : Nat) : Option Nat :=
  if index = removed then none else some (if index < removed then index else index - 1)

theorem removedGone (r : Nat) : shifted r r = none := by simp [shifted]
theorem distinctOwners (r a b : Nat) (ha : a ≠ r) (hb : b ≠ r)
    (same : shifted r a = shifted r b) : a = b := by
  simp [shifted, ha, hb] at same
  split at same <;> split at same <;> omega

theorem preserveState (before after : List Bool) (old : Bool) (i : Nat) :
    (before ++ after)[i]? =
    (before ++ old :: after)[if i < before.length then i else i + 1]? := by
  split
  · rw [List.getElem?_append_left (by omega), List.getElem?_append_left (by omega)]
  · rw [List.getElem?_append_right (by omega), List.getElem?_append_right (by omega)]
    rw [show i + 1 - before.length = (i - before.length) + 1 by omega]
    simp

end Radio.ImportState
