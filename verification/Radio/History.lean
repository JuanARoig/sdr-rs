import Std

namespace Radio.History

def retain (cap total : Nat) : Nat × Nat :=
  (total - cap, min cap total)

theorem bounded (cap total : Nat) : (retain cap total).2 ≤ cap := by
  exact Nat.min_le_left _ _

theorem account (cap total : Nat) : (retain cap total).1 + (retain cap total).2 = total := by
  unfold retain
  simp only
  omega

def recent (cap : Nat) (samples : List α) := samples.drop (retain cap samples.length).1

theorem recentLength (cap : Nat) (samples : List α) :
    (recent cap samples).length = min cap samples.length := by
  simp only [recent, retain, List.length_drop]
  omega

theorem preservesSuffix (cap : Nat) (old fresh : List α) :
    recent cap (recent cap old ++ fresh) = recent cap (old ++ fresh) := by
  unfold recent retain
  simp only [List.length_append, List.length_drop]
  rw [← List.drop_append_of_le_length (by omega), List.drop_drop]
  congr 1
  omega

def due (start duration now last : Nat) : Bool :=
  decide (start ≤ now ∧ now < start + duration ∧ last < start)

theorem noDuplicate (s d now last : Nat) (h : s ≤ last) : due s d now last = false := by
  simp [due, Nat.not_lt.mpr h]

theorem wakeWithin (s d now last : Nat) (a : s ≤ now) (b : now < s+d) (c : last < s) :
    due s d now last = true := by simp [due, a, b, c]

theorem neverPastEnd (s d now last : Nat) (h : s+d ≤ now) : due s d now last = false := by
  simp [due, Nat.not_lt.mpr h]

def takeJob (busy active ready : Bool) := ready && !busy && !active

theorem conflict (busy active ready : Bool) (h : busy || active) :
    takeJob busy active ready = false := by
  cases busy <;> cases active <;> simp_all [takeJob]

def rotate (written block : Nat) := decide (written + block ≥ 4294967200)

theorem partFits (written block : Nat) (h : block < 4294967200) :
    (if rotate written block then block else written + block) < 4294967200 := by
  simp only [rotate, decide_eq_true_eq]
  split <;> omega

/-- 0 stops the worker, 1 waits, 2 mutes, 3 enables playback. -/
def command (status : Nat) := if 1 ≤ status ∧ status ≤ 3 then status else 0

theorem stopOnUnknown (n : Nat) (h : n = 0 ∨ n > 3) : command n = 0 := by
  unfold command
  split <;> omega

def notification (live token current : Nat) :=
  if current = 0 ∨ token ≠ current then 0 else command live

theorem staleStops (cmd token current : Nat) (h : token ≠ current) :
    notification cmd token current = 0 := by simp [notification, h]

def limitDial (hz : Int) := max 24000000 (min 1766000000 hz)

theorem dragRange (hz : Int) :
    24000000 ≤ limitDial hz ∧ limitDial hz ≤ 1766000000 := by
  unfold limitDial
  omega

def canDelete (inFolder wav active confirmed : Bool) :=
  inFolder && wav && !active && confirmed

theorem protectActive (inside wav confirmed : Bool) :
    canDelete inside wav true confirmed = false := by simp [canDelete]

end Radio.History
