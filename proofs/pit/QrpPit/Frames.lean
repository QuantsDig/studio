import QrpPit.Expr

/-!
# Longer frames, and bars made of minutes

An expression over the bars of a frame may read a longer frame of the same pair
(`d1.close` in an expression over 5-minute bars). A bar of the primary frame reads the last
bar of the longer frame that has **ended** by its own end, so a bar of the longer frame
that is still being made is not read (`crates/qrp-dsl/src/eval/bars.rs`, `ended`).

`pit_frames` is the theorem for the two frames; `pit_minutes` goes down to the minutes the
bars are made of: the value at a bar is decided by the minutes before the bar's end.
-/

namespace Qrp

variable {F V : Type}

/-- A longer frame's series read at the primary's bars: `ended t` is how many of the longer
frame's bars have ended by the end of the primary's bar `t`; the bar reads the last of them,
and is unknown before the first. -/
def readUpper (missing : V) (ended : Nat → Nat) (u : Series V) : Series V :=
  fun t => if ended t = 0 then missing else u (ended t - 1)

/-- The inputs of an expression that reads both frames: the primary's fields, and the
values of expressions over the longer frame's bars (`rolling_mean(d1.close, 5)` counts the
longer frame's bars) read at the primary's bars. -/
def joined {K : Type} (missing : V) (ended : Nat → Nat) (upper : K → Expr F V)
    (x u : Inputs F V) : Inputs (F ⊕ K) V
  | .inl f => x f
  | .inr k => readUpper missing ended (Expr.eval (upper k) u)

/-- **Point in time, two frames.** Take an expression over the primary's fields and over
expressions of a longer frame, all without `lead`. If two worlds have the same primary bars
up to bar `t`, and the same bars of the longer frame among those that have ended by the end
of bar `t`, the value at bar `t` is the same. Bars of the longer frame that have not ended
do not reach it. -/
theorem pit_frames {K : Type} (missing : V) (ended : Nat → Nat)
    (hmono : ∀ s t, s ≤ t → ended s ≤ ended t)
    (upper : K → Expr F V) (hupper : ∀ k, (upper k).noLead = true)
    (e : Expr (F ⊕ K) V) (he : e.noLead = true)
    (x x' u u' : Inputs F V) (t : Nat)
    (hx : Inputs.SameUpTo t x x')
    (hu : ∀ f j, j < ended t → u f j = u' f j) :
    Expr.eval e (joined missing ended upper x u) t
      = Expr.eval e (joined missing ended upper x' u') t := by
  apply Expr.pit e he
  intro f
  cases f with
  | inl f => exact hx f
  | inr k =>
    intro s hs
    simp only [joined, readUpper]
    split
    · rfl
    · apply Expr.pit (upper k) (hupper k)
      intro f j hj
      have := hmono s t hs
      exact hu f j (by omega)

/-! ## Bars made of minutes -/

/-- A bar that begins at minute `first` and spans `width` minutes: a function of the minutes
`first, …, first + width - 1` (its open, high, low and close are such functions). -/
def barOf {M : Type} (g : List M → V) (minutes : Nat → M) (first width : Nat) : V :=
  g ((List.range width).map fun i => minutes (first + i))

theorem barOf_congr {M : Type} (g : List M → V) (m m' : Nat → M) (first width : Nat)
    (h : ∀ τ, τ < first + width → m τ = m' τ) :
    barOf g m first width = barOf g m' first width := by
  unfold barOf
  congr 1
  apply List.map_congr_left
  intro i hi
  have : i < width := List.mem_range.mp hi
  exact h (first + i) (by omega)

/-- **Point in time, down to the minutes.** The primary's bar `s` begins at minute
`openP s` and spans `w` minutes; the longer frame's bar `j` begins at `openU j` and spans
`W`. `ended` counts only bars of the longer frame that end by the primary bar's end
(`hended`: the engine's rule `openU j + W ≤ openP t + w`). Then two streams of minutes that
are the same before the end of the primary's bar `t` give the same value at bar `t`:
nothing at or after the bar's end reaches it. -/
theorem pit_minutes {K M : Type} (missing : V) (ended : Nat → Nat)
    (openP openU : Nat → Nat) (w W : Nat)
    (hopen : ∀ s t, s ≤ t → openP s ≤ openP t)
    (hmono : ∀ s t, s ≤ t → ended s ≤ ended t)
    (hended : ∀ t j, j < ended t → openU j + W ≤ openP t + w)
    (make : F → List M → V)
    (upper : K → Expr F V) (hupper : ∀ k, (upper k).noLead = true)
    (e : Expr (F ⊕ K) V) (he : e.noLead = true)
    (m m' : Nat → M) (t : Nat)
    (hm : ∀ τ, τ < openP t + w → m τ = m' τ) :
    Expr.eval e (joined missing ended upper
        (fun f s => barOf (make f) m (openP s) w)
        (fun f j => barOf (make f) m (openU j) W)) t
      = Expr.eval e (joined missing ended upper
        (fun f s => barOf (make f) m' (openP s) w)
        (fun f j => barOf (make f) m' (openU j) W)) t := by
  apply pit_frames missing ended hmono upper hupper e he
  · intro f s hs
    apply barOf_congr
    intro τ hτ
    have := hopen s t hs
    exact hm τ (by omega)
  · intro f j hj
    apply barOf_congr
    intro τ hτ
    have := hended t j hj
    exact hm τ (by omega)

end Qrp
