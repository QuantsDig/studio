import QrpPit.Swing

/-!
# Functions of the DSL, written out, and run

Some functions of the DSL written as expressions of the model (`Expr`), with their contents:
what `lag`, the windows, the functions with a `start`, the functions of events and the swing
points compute. The values are whole numbers or unknown (`Option Int`), so that the engine,
which computes in floating point, gives exactly the same numbers on whole-number bars.

`cases` pairs each with the text of the same expression in the DSL. `Oracle.lean` runs them
over bars it makes and writes the values to `oracle.tsv`; the engine's test
(`crates/qrp-dsl/tests/proofs_oracle.rs`) evaluates the texts over the same bars and asks
for the same values. `cases_pass` says every one of them passes the check of `Expr.pit`: what
is run here is what the theorem is about.
-/

namespace Qrp.Model

/-- A whole number, or unknown. -/
abbrev Val := Option Int

/-- The fields of a bar. -/
inductive Field where
  | open_ | high | low | close
deriving DecidableEq

abbrev E := Expr Field Val

/-- The numbers of a list with nothing unknown in it. -/
def known (xs : List Val) : Option (List Int) := xs.mapM id

def lift2 (f : Int → Int → Int) : Val → Val → Val
  | some a, some b => some (f a b)
  | _, _ => none

/-- A comparison: 1 or 0, unknown when a side is. -/
def compare2 (p : Int → Int → Bool) : Val → Val → Val :=
  lift2 fun a b => if p a b then 1 else 0

def sub (a b : E) : E := .map2 (lift2 (· - ·)) a b
def gt (a b : E) : E := .map2 (compare2 fun x y => decide (x > y)) a b
def lt (a b : E) : E := .map2 (compare2 fun x y => decide (x < y)) a b

/-- `lag(a, n)`. -/
def lag (n : Nat) (a : E) : E := Expr.lag none n a

/-- `difference(a, n)`. -/
def difference (n : Nat) (a : E) : E := sub a (lag n a)

/-- A window of `n` values, all known: `g` of them; unknown before there are `n`. -/
def rolling (n : Nat) (g : List Int → Int) (a : E) : E :=
  Expr.window n (fun xs => if xs.length = n then (known xs).map g else none) a

def sum (xs : List Int) : Int := xs.foldl (· + ·) 0
def least (xs : List Int) : Int := xs.foldl min (xs.headD 0)
def most (xs : List Int) : Int := xs.foldl max (xs.headD 0)

/-- `cumulative_max(a, start=first)` and `cumulative_sum(a, start=first)`. -/
def cumulative (g : List Int → Int) (a : E) : E :=
  Expr.since 0 (fun xs => (known xs).map g) a

/-- `bars_since(c, start=first)`: the bars since `c` was last true; unknown before the
first time. -/
def barsSince (c : E) : E :=
  Expr.since 0 (fun cs => (cs.reverse.findIdx? (· == some 1)).map Int.ofNat) c

/-- `value_when(c, a, start=first, nth=n)`: `a` at the `n`-th last bar where `c` was true. -/
def valueWhen (n : Nat) (c a : E) : E :=
  Expr.sinceWhen 0
    (fun ps => ((ps.reverse.filter fun p => p.1 == some 1)[n - 1]?).bind (·.2)) c a

/-- `min_since` / `max_since(c, a, start=first)`: `g` of `a` from the bar where `c` was last
true to this bar, both included. -/
def sinceLast (g : List Int → Int) (c a : E) : E :=
  Expr.sinceWhen 0
    (fun ps =>
      let newest := ps.reverse
      match newest.findIdx? (·.1 == some 1) with
      | none => none
      | some i => (known ((newest.take (i + 1)).map (·.2))).map g)
    c a

def valLt : Val → Val → Bool
  | some a, some b => decide (a < b)
  | _, _ => false

def valLe : Val → Val → Bool
  | some a, some b => decide (a ≤ b)
  | _, _ => false

/-- What a swing function reads of the `n`-th newest point known at the bar. -/
def swing (k n : Nat) (read : Nat → SwingPoint Val → Val) (high low : E) : E :=
  .past2
    (fun t highs lows =>
      ((pointsOfPast none valLt valLe k t highs lows)[n - 1]?).bind (read t))
    high low

/-- `swing_price(high, low, k, n)`. -/
def swingPrice (k n : Nat) : E → E → E := swing k n fun _ p => p.price

/-- `swing_side(high, low, k, n)`: 1 for a peak, −1 for a valley. -/
def swingSide (k n : Nat) : E → E → E := swing k n fun _ p => some (if p.peak then 1 else -1)

/-- `swing_bars(high, low, k, n)`: the bars since the point's own. -/
def swingBars (k n : Nat) : E → E → E := swing k n fun t p => some (Int.ofNat (t - p.bar))

def o : E := .field .open_
def h : E := .field .high
def l : E := .field .low
def c : E := .field .close

/-- The text of an expression in the DSL (the primary input is `m`), and the same expression
in the model. -/
def cases : List (String × E) := [
  ("lag(m.close, 3)", lag 3 c),
  ("difference(m.close, 2)", difference 2 c),
  ("rolling_sum(m.high, 5)", rolling 5 sum h),
  ("rolling_min(m.low, 7)", rolling 7 least l),
  ("rolling_max(m.high, 7)", rolling 7 most h),
  ("cumulative_max(m.high, start=first)", cumulative most h),
  ("cumulative_sum(m.close - m.open, start=first)", cumulative sum (sub c o)),
  ("bars_since(m.close > m.open, start=first)", barsSince (gt c o)),
  ("value_when(m.close > m.open, m.low, start=first)", valueWhen 1 (gt c o) l),
  ("value_when(m.close > m.open, m.low, start=first, nth=3)", valueWhen 3 (gt c o) l),
  ("max_since(m.close < m.open, m.high, start=first)", sinceLast most (lt c o) h),
  ("min_since(m.close > m.open, m.low, start=first)", sinceLast least (gt c o) l),
  ("swing_price(m.high, m.low, 2)", swingPrice 2 1 h l),
  ("swing_price(m.high, m.low, 3, 2)", swingPrice 3 2 h l),
  ("swing_side(m.high, m.low, 2)", swingSide 2 1 h l),
  ("swing_side(m.high, m.low, 1, 4)", swingSide 1 4 h l),
  ("swing_bars(m.high, m.low, 2, 3)", swingBars 2 3 h l),
  ("rolling_max(lag(m.high, 1), 4) - rolling_min(m.low, 4)",
    sub (rolling 4 most (lag 1 h)) (rolling 4 least l)),
  ("lag(rolling_sum(m.close, 3), 2)", lag 2 (rolling 3 sum c)),
  ("value_when(m.high > lag(m.high, 1), rolling_min(m.low, 3), start=first, nth=2)",
    valueWhen 2 (gt h (lag 1 h)) (rolling 3 least l))
]

/-- Every expression that is run passes the check of `Expr.pit`. -/
theorem cases_pass : cases.all (fun case => case.2.noLead) = true := rfl

end Qrp.Model
