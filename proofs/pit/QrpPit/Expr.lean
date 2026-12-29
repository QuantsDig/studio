import QrpPit.Series

/-!
# Expressions, and the theorem that they read no later bar

`Expr` is the shape of an expression of the DSL (docs/spec/dsl.md): fields, constants,
functions of the bar's own values, and functions of the values up to the bar. Every function
of the DSL is one of these shapes (`lag`, the windows, the functions with a `start`, the
functions of events are given below as examples of the last).

`lead` reads a later bar. No function of the DSL has this shape; it is here so that the
theorem says something: an expression without it reads no later bar (`Expr.pit`), and one
with it can (`lead_reads_a_later_bar`).
-/

namespace Qrp

/-- The shape of an expression over the fields `F` with values `V`. -/
inductive Expr (F V : Type) where
  /-- A field of the bar: `c.close`. -/
  | field (f : F)
  /-- A constant. -/
  | const (v : V)
  /-- What the bar's own place in time decides: `weekday()`, `c.hour`. -/
  | clock (g : Nat → V)
  /-- A function of one value of the same bar: `abs`, `log`, `is_known`, a score. -/
  | map1 (g : V → V) (a : Expr F V)
  /-- A function of two values of the same bar: `+`, `<`, `max`. -/
  | map2 (g : V → V → V) (a b : Expr F V)
  /-- A function of three values of the same bar: `if`, `clip`, `between`. -/
  | map3 (g : V → V → V → V) (a b c : Expr F V)
  /-- A function of the bar's number and one series' values up to the bar: `lag`,
  `rolling_mean`, `ema`, `cumulative_max`, `month_start`. -/
  | past1 (g : Nat → List V → V) (a : Expr F V)
  /-- The same of two series: `rolling_corr`, `value_when`, `max_since`. -/
  | past2 (g : Nat → List V → List V → V) (a b : Expr F V)
  /-- The same of three series: `rolling_corr_when`, the swing points of a high and a low
  with a third. -/
  | past3 (g : Nat → List V → List V → List V → V) (a b c : Expr F V)
  /-- The value `n` bars later. Not a function of the DSL. -/
  | lead (n : Nat) (a : Expr F V)

namespace Expr

variable {F V : Type}

/-- The value of an expression at each bar. -/
def eval : Expr F V → Inputs F V → Series V
  | field f, x => x f
  | const v, _ => fun _ => v
  | clock g, _ => g
  | map1 g a, x => fun t => g (eval a x t)
  | map2 g a b, x => fun t => g (eval a x t) (eval b x t)
  | map3 g a b c, x => fun t => g (eval a x t) (eval b x t) (eval c x t)
  | past1 g a, x => fun t => g t (upTo (eval a x) t)
  | past2 g a b, x => fun t => g t (upTo (eval a x) t) (upTo (eval b x) t)
  | past3 g a b c, x =>
      fun t => g t (upTo (eval a x) t) (upTo (eval b x) t) (upTo (eval c x) t)
  | lead n a, x => fun t => eval a x (t + n)

/-- The check: the expression has no `lead` in it. -/
def noLead : Expr F V → Bool
  | field _ | const _ | clock _ => true
  | map1 _ a | past1 _ a => noLead a
  | map2 _ a b | past2 _ a b => noLead a && noLead b
  | map3 _ a b c | past3 _ a b c => noLead a && noLead b && noLead c
  | lead _ _ => false

/-- **Point in time.** An expression that passes the check has, at bar `t`, the same value
for any two sets of inputs that are the same up to bar `t`: what the inputs hold after bar
`t` does not reach the value at bar `t`. -/
theorem pit (e : Expr F V) (he : e.noLead = true) (x y : Inputs F V) (t : Nat)
    (h : Inputs.SameUpTo t x y) : eval e x t = eval e y t := by
  induction e generalizing t with
  | field f => exact h f t (Nat.le_refl t)
  | const v => rfl
  | clock g => rfl
  | map1 g a iha =>
    simp only [noLead] at he
    simp only [eval, iha he t h]
  | map2 g a b iha ihb =>
    simp only [noLead, Bool.and_eq_true] at he
    simp only [eval, iha he.1 t h, ihb he.2 t h]
  | map3 g a b c iha ihb ihc =>
    simp only [noLead, Bool.and_eq_true] at he
    simp only [eval, iha he.1.1 t h, ihb he.1.2 t h, ihc he.2 t h]
  | past1 g a iha =>
    simp only [noLead] at he
    have ha : upTo (eval a x) t = upTo (eval a y) t :=
      upTo_congr fun s hs => iha he s (h.mono hs)
    simp only [eval, ha]
  | past2 g a b iha ihb =>
    simp only [noLead, Bool.and_eq_true] at he
    have ha : upTo (eval a x) t = upTo (eval a y) t :=
      upTo_congr fun s hs => iha he.1 s (h.mono hs)
    have hb : upTo (eval b x) t = upTo (eval b y) t :=
      upTo_congr fun s hs => ihb he.2 s (h.mono hs)
    simp only [eval, ha, hb]
  | past3 g a b c iha ihb ihc =>
    simp only [noLead, Bool.and_eq_true] at he
    have ha : upTo (eval a x) t = upTo (eval a y) t :=
      upTo_congr fun s hs => iha he.1.1 s (h.mono hs)
    have hb : upTo (eval b x) t = upTo (eval b y) t :=
      upTo_congr fun s hs => ihb he.1.2 s (h.mono hs)
    have hc : upTo (eval c x) t = upTo (eval c y) t :=
      upTo_congr fun s hs => ihc he.2 s (h.mono hs)
    simp only [eval, ha, hb, hc]
  | lead n a _ => simp [noLead] at he

/-- The same for every bar up to `t`: the values up to bar `t` are those of the inputs up
to bar `t`. Cutting the inputs off after bar `t`, or replacing what comes after, changes
none of them (what the tests `crates/qrp-dsl/tests/pit.rs` and `pit_days.rs` try on the
engine itself). -/
theorem pit_upTo (e : Expr F V) (he : e.noLead = true) (x y : Inputs F V) (t : Nat)
    (h : Inputs.SameUpTo t x y) : SameUpTo t (eval e x) (eval e y) :=
  fun s hs => pit e he x y s (h.mono hs)

/-- The check is needed: `lead` reads a later bar. Two inputs that are the same at bar 0
give `lead 1` different values at bar 0. -/
theorem lead_reads_a_later_bar :
    ∃ (x y : Inputs Unit Nat), Inputs.SameUpTo 0 x y ∧
      eval (lead 1 (field ())) x 0 ≠ eval (lead 1 (field ())) y 0 := by
  refine ⟨fun _ _ => 0, fun _ s => s, ?_, ?_⟩
  · intro f s hs
    have : s = 0 := by omega
    simp [this]
  · simp [eval]

/-! ## The functions of the DSL as these shapes

The value an unknown result has (`missing`: in the engine a NaN with a reason) is given, so
`V` stays any type. -/

/-- `lag(a, n)`: the value `n` bars before, unknown in the first `n` bars. -/
def lag (missing : V) (n : Nat) (a : Expr F V) : Expr F V :=
  past1 (fun t past => if n ≤ t then past.getD (t - n) missing else missing) a

theorem eval_lag (missing : V) (n : Nat) (a : Expr F V) (x : Inputs F V) (t : Nat) :
    eval (lag missing n a) x t = if n ≤ t then eval a x (t - n) else missing := by
  simp only [lag, eval]
  split
  · have h := getElem?_upTo (eval a x) t (t - n) (by omega)
    simp [List.getD, h]
  · rfl

/-- A function of the last `n` values (`rolling_mean(a, n)` and the other windows): `g` is
given the values of the bars `t + 1 - n, …, t`, fewer in the first bars. -/
def window (n : Nat) (g : List V → V) (a : Expr F V) : Expr F V :=
  past1 (fun t past => g (past.drop (t + 1 - n))) a

/-- A function of the values from the bar `start` on (`cumulative_max(a, start=…)`, `ema`,
`wilder_mean`): `g` is given the values of the bars `start, …, t`. -/
def since (start : Nat) (g : List V → V) (a : Expr F V) : Expr F V :=
  past1 (fun _ past => g (past.drop start)) a

/-- A function of a condition's and a series' values from the bar `start` on
(`value_when`, `bars_since`, `max_since`): `g` is given the pairs of the bars
`start, …, t`. -/
def sinceWhen (start : Nat) (g : List (V × V) → V) (c a : Expr F V) : Expr F V :=
  past2 (fun _ cs past => g ((cs.zip past).drop start)) c a

theorem noLead_lag (missing : V) (n : Nat) (a : Expr F V) :
    (lag missing n a).noLead = a.noLead := rfl

theorem noLead_window (n : Nat) (g : List V → V) (a : Expr F V) :
    (window n g a).noLead = a.noLead := rfl

theorem noLead_since (start : Nat) (g : List V → V) (a : Expr F V) :
    (since start g a).noLead = a.noLead := rfl

theorem noLead_sinceWhen (start : Nat) (g : List (V × V) → V) (c a : Expr F V) :
    (sinceWhen start g c a).noLead = (c.noLead && a.noLead) := rfl

end Expr

end Qrp
