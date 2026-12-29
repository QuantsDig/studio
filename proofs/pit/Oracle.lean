import QrpPit

/-! Writes `oracle.tsv` to the standard output: bars made here (whole numbers) and the
values of `Qrp.Model.cases` over them. `lean --run Oracle.lean`; `scripts/check-proofs.sh`
compares the output with the file in the repository. -/

open Qrp Qrp.Model

/-- splitmix64. -/
def mix (state : UInt64) : UInt64 × UInt64 :=
  let s := state + 0x9e3779b97f4a7c15
  let z := (s ^^^ (s >>> 30)) * 0xbf58476d1ce4e5b9
  let z := (z ^^^ (z >>> 27)) * 0x94d049bb133111eb
  (s, z ^^^ (z >>> 31))

/-- `n` bars: open, high, low, close around a level that wanders by whole numbers (equal
highs and lows happen often). -/
def bars (n : Nat) : Array (Int × Int × Int × Int) := Id.run do
  let mut out := #[]
  let mut state : UInt64 := 0x51ab
  let mut level : Int := 1500
  for _ in [0:n] do
    let (s1, a) := mix state
    let (s2, b) := mix s1
    let (s3, d) := mix s2
    let (s4, e) := mix s3
    state := s4
    level := level + Int.ofNat (a % 7).toNat - 3
    let open_ := level + Int.ofNat (b % 5).toNat - 2
    let close := level + Int.ofNat (d % 5).toNat - 2
    let high := max open_ close + Int.ofNat (e % 3).toNat
    let low := min open_ close - Int.ofNat ((e >>> 8) % 3).toNat
    out := out.push (open_, high, low, close)
  return out

def render (v : Val) : String :=
  match v with
  | some x => toString x
  | none => "-"

def main : IO Unit := do
  let n := 160
  let rows := bars n
  let inputs : Inputs Field Val := fun f t =>
    match rows[t]? with
    | none => none
    | some (open_, high, low, close) =>
      some (match f with
        | .open_ => open_
        | .high => high
        | .low => low
        | .close => close)
  IO.println "# proofs/pit/Oracle.lean が書く。手で直さない（scripts/check-proofs.sh が作り直して比べる）。"
  for (open_, high, low, close) in rows do
    IO.println s!"bar\t{open_}\t{high}\t{low}\t{close}"
  for (text, e) in cases do
    let values := (List.range n).map fun t => render (Expr.eval e inputs t)
    IO.println s!"case\t{text}\t{" ".intercalate values}"
