/-!
# Series and what it means to read no later bar

A series gives a value at each bar; bar 0 is the first. The values are of any type `V`:
numbers, numbers with a reason for being unknown, or one value per instrument of a day (so
that a function across instruments is a function of one day's value). Nothing here depends
on what `V` is, and so nothing depends on how numbers are rounded.
-/

namespace Qrp

/-- A series: the value at each bar. -/
abbrev Series (V : Type) := Nat → V

/-- Two series are the same up to bar `t` (bar `t` included). -/
def SameUpTo {V : Type} (t : Nat) (x y : Series V) : Prop :=
  ∀ s, s ≤ t → x s = y s

theorem SameUpTo.mono {V : Type} {t s : Nat} {x y : Series V}
    (h : SameUpTo t x y) (hs : s ≤ t) : SameUpTo s x y :=
  fun r hr => h r (Nat.le_trans hr hs)

/-- The inputs of an expression: a series for each field (`close`, `high`, …). -/
abbrev Inputs (F V : Type) := F → Series V

/-- Two sets of inputs are the same up to bar `t`: whatever came after may differ. -/
def Inputs.SameUpTo {F V : Type} (t : Nat) (x y : Inputs F V) : Prop :=
  ∀ f, Qrp.SameUpTo t (x f) (y f)

theorem Inputs.SameUpTo.mono {F V : Type} {t s : Nat} {x y : Inputs F V}
    (h : Inputs.SameUpTo t x y) (hs : s ≤ t) : Inputs.SameUpTo s x y :=
  fun f => (h f).mono hs

/-- The values of a series at the bars `0, …, t`, the oldest first. -/
def upTo {V : Type} (x : Series V) (t : Nat) : List V :=
  (List.range (t + 1)).map x

theorem upTo_congr {V : Type} {t : Nat} {x y : Series V} (h : SameUpTo t x y) :
    upTo x t = upTo y t := by
  unfold upTo
  apply List.map_congr_left
  intro s hs
  have : s < t + 1 := List.mem_range.mp hs
  exact h s (by omega)

theorem length_upTo {V : Type} (x : Series V) (t : Nat) : (upTo x t).length = t + 1 := by
  simp [upTo]

theorem getElem?_upTo {V : Type} (x : Series V) (t i : Nat) (h : i ≤ t) :
    (upTo x t)[i]? = some (x i) := by
  have : i < t + 1 := by omega
  simp [upTo, this]

end Qrp
