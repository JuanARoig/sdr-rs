import Lean
import Radio

open Lean in
run_cmd do
  let env ← getEnv
  let mut checked : Nat := 0
  for (name, info) in env.constants do
    let some mod := env.getModuleIdxFor? name | continue
    let src := env.header.moduleNames[mod.toNat]!
    unless (`Radio).isPrefixOf src do continue
    if info.isAxiom then throwError "Unexpected axiom {name}"
    unless info.isTheorem do continue
    for ax in ← Lean.collectAxioms name do
      unless #[`propext, `Classical.choice, `Quot.sound].contains ax do
        throwError "{name} depends on {ax}"
    checked := checked + 1
  if checked == 0 then throwError "No declarations found"
  logInfo m!"Axiom audit passed for {checked} theorem declarations, including generated lemmas"
