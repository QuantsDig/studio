import QrpPit.Expr

/-!
# Swing points

A bar `c` is a peak of width `k` when its high is above the highs of the `k` bars before it
and not below the highs of the `k` bars after it (a valley: the same of the lows, turned
over). Whether bar `c` is a peak is therefore known only at bar `c + k`: the definition
itself reads later bars. The engine (`crates/qrp-dsl/src/eval/bars.rs`, `Swings::step`)
looks, at bar `t`, at the bar `t - k` only, and keeps the peaks and valleys in turns (of two
in a row the more extreme stays).

Here the definition is written as it stands, reading the bars after `c`, and it is proved
that the points known at bar `t` are decided by the bars up to `t` (`points_pit`), that a
point is never known before `k` bars after it (`bar_add_le_of_mem_points`), and that the
points computed from the list of values up to bar `t` alone are the same points
(`pointsOfPast_eq`), which is what makes the swing functions expressions of the shape
`past2`.
-/

namespace Qrp

variable {V : Type}

/-- A swing point: a peak or a valley, its price, and its bar. -/
structure SwingPoint (V : Type) where
  peak : Bool
  price : V
  bar : Nat
deriving DecidableEq

/-- Bar `c` is an extreme of width `k` of the series `x`: `above a b` says `b` is strictly
beyond `a`, `notBelow a b` that `b` is at least `a` (for a peak of highs: `a < b` and
`a ≤ b`; for a valley of lows the same turned over). The `k` bars before must be strictly
inside, the `k` bars after may be equal. Reads the bars `c - k, …, c + k`. -/
def isExtreme (above notBelow : V → V → Bool) (x : Series V) (k c : Nat) : Bool :=
  (List.range k).all (fun i => above (x (c - k + i)) (x c)) &&
    (List.range k).all (fun i => notBelow (x (c + 1 + i)) (x c))

/-- The points with a new one taken in: after a point of the other side it is added; after
one of the same side the more extreme of the two stays. The newest point is the head. -/
def takeIn (above : V → V → Bool) (points : List (SwingPoint V)) (p : SwingPoint V) :
    List (SwingPoint V) :=
  match points with
  | [] => [p]
  | last :: rest =>
    if last.peak = p.peak then
      if above last.price p.price then p :: rest else last :: rest
    else p :: last :: rest

/-- What bar `t` does to the points: from bar `2k` on it looks at bar `t - k`, the valley
first and then the peak. `lt` is the order of the prices and `le` its closure. -/
def swingStep (lt le : V → V → Bool) (high low : Series V) (k t : Nat)
    (points : List (SwingPoint V)) : List (SwingPoint V) :=
  if 2 * k ≤ t then
    let c := t - k
    let points :=
      if isExtreme (fun a b => lt b a) (fun a b => le b a) low k c then
        takeIn (fun a b => lt b a) points ⟨false, low c, c⟩
      else points
    if isExtreme lt le high k c then takeIn lt points ⟨true, high c, c⟩ else points
  else points

/-- The points known at bar `t`. -/
def points (lt le : V → V → Bool) (high low : Series V) (k : Nat) : Nat → List (SwingPoint V)
  | 0 => swingStep lt le high low k 0 []
  | t + 1 => swingStep lt le high low k (t + 1) (points lt le high low k t)

theorem all_range_congr (k : Nat) (f g : Nat → Bool) (h : ∀ i, i < k → f i = g i) :
    (List.range k).all f = (List.range k).all g := by
  induction k with
  | zero => rfl
  | succ k ih =>
    simp only [List.range_succ, List.all_append, List.all_cons, List.all_nil, Bool.and_true]
    rw [ih (fun i hi => h i (Nat.lt_succ_of_lt hi)), h k (Nat.lt_succ_self k)]

theorem isExtreme_congr (above notBelow : V → V → Bool) (x y : Series V) (k c t : Nat)
    (hc : c + k ≤ t) (h : SameUpTo t x y) :
    isExtreme above notBelow x k c = isExtreme above notBelow y k c := by
  unfold isExtreme
  have hcc : x c = y c := h c (by omega)
  congr 1
  · apply all_range_congr
    intro i hi
    rw [h (c - k + i) (by omega), hcc]
  · apply all_range_congr
    intro i hi
    rw [h (c + 1 + i) (by omega), hcc]

theorem swingStep_congr (lt le : V → V → Bool) (high low high' low' : Series V) (k t : Nat)
    (ps : List (SwingPoint V)) (hh : SameUpTo t high high') (hl : SameUpTo t low low') :
    swingStep lt le high low k t ps = swingStep lt le high' low' k t ps := by
  unfold swingStep
  split
  · next hk =>
    have hc : t - k + k ≤ t := by omega
    simp only [isExtreme_congr _ _ low low' k (t - k) t hc hl,
      isExtreme_congr _ _ high high' k (t - k) t hc hh,
      hl (t - k) (by omega), hh (t - k) (by omega)]
  · rfl

/-- **Point in time, swing points.** The points known at bar `t` are the same for any two
series of highs and lows that are the same up to bar `t`, although whether a bar is a peak
is defined by the bars after it. -/
theorem points_pit (lt le : V → V → Bool) (high low high' low' : Series V) (k t : Nat)
    (hh : SameUpTo t high high') (hl : SameUpTo t low low') :
    points lt le high low k t = points lt le high' low' k t := by
  induction t with
  | zero => exact swingStep_congr lt le high low high' low' k 0 [] hh hl
  | succ t ih =>
    simp only [points]
    rw [ih (hh.mono (Nat.le_succ t)) (hl.mono (Nat.le_succ t))]
    exact swingStep_congr lt le high low high' low' k (t + 1) _ hh hl

theorem mem_takeIn (above : V → V → Bool) (ps : List (SwingPoint V)) (p q : SwingPoint V)
    (h : q ∈ takeIn above ps p) : q = p ∨ q ∈ ps := by
  unfold takeIn at h
  split at h
  · simp only [List.mem_singleton] at h
    exact Or.inl h
  · next last rest =>
    split at h
    · split at h
      · rcases List.mem_cons.mp h with h | h
        · exact Or.inl h
        · exact Or.inr (List.mem_cons_of_mem _ h)
      · exact Or.inr h
    · rcases List.mem_cons.mp h with h | h
      · exact Or.inl h
      · exact Or.inr h

/-- A point is known only `k` bars after its own bar, or later. -/
theorem bar_add_le_of_mem_points (lt le : V → V → Bool) (high low : Series V) (k t : Nat)
    (p : SwingPoint V) (hp : p ∈ points lt le high low k t) : p.bar + k ≤ t := by
  have step : ∀ (t : Nat) (ps : List (SwingPoint V)),
      (∀ q, q ∈ ps → q.bar + k ≤ t) →
      ∀ q, q ∈ swingStep lt le high low k t ps → q.bar + k ≤ t := by
    intro t ps hps q hq
    unfold swingStep at hq
    split at hq
    · next hk =>
      have inner : ∀ r, r ∈ (if isExtreme (fun a b => lt b a) (fun a b => le b a) low k (t - k)
          then takeIn (fun a b => lt b a) ps ⟨false, low (t - k), t - k⟩ else ps) →
          r.bar + k ≤ t := by
        intro r hr
        split at hr
        · rcases mem_takeIn _ _ _ _ hr with h | h
          · rw [h]; simp only; omega
          · exact hps r h
        · exact hps r hr
      simp only at hq
      split at hq
      · rcases mem_takeIn _ _ _ _ hq with h | h
        · rw [h]; simp only; omega
        · exact inner q h
      · exact inner q hq
    · exact hps q hq
  induction t generalizing p with
  | zero =>
    exact step 0 [] (fun q hq => absurd hq (List.not_mem_nil)) p hp
  | succ t ih =>
    simp only [points] at hp
    exact step (t + 1) _ (fun q hq => Nat.le_succ_of_le (ih q hq)) p hp

/-- A series whose first values are those of a list. -/
def ofList (default : V) (xs : List V) : Series V := fun i => xs.getD i default

theorem sameUpTo_ofList_upTo (default : V) (x : Series V) (t : Nat) :
    SameUpTo t (ofList default (upTo x t)) x := by
  intro s hs
  simp [ofList, List.getD, getElem?_upTo x t s hs]

/-- The points computed from the values up to bar `t` alone, as a function an expression of
the shape `past2` may be (`swing_price`, `swing_side`, `swing_bars`, `swing_event` and
`swing_open` read them). -/
def pointsOfPast (default : V) (lt le : V → V → Bool) (k t : Nat) (highs lows : List V) :
    List (SwingPoint V) :=
  points lt le (ofList default highs) (ofList default lows) k t

/-- Computed from the past alone, the points are the points of the definition. -/
theorem pointsOfPast_eq (default : V) (lt le : V → V → Bool) (high low : Series V)
    (k t : Nat) :
    pointsOfPast default lt le k t (upTo high t) (upTo low t) = points lt le high low k t :=
  points_pit lt le _ _ high low k t (sameUpTo_ofList_upTo default high t)
    (sameUpTo_ofList_upTo default low t)

end Qrp
