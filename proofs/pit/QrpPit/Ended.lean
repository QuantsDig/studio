import QrpPit.Frames

/-!
# The engine's count of the bars that have ended

`pit_minutes` asks of `ended` two things: it does not go down, and it counts only bars of
the longer frame that end by the primary bar's end. Here the count is written the way the
engine computes it (`crates/qrp-dsl/src/eval/bars.rs`, `ended`: one pass over the primary's
bars, moving a mark over the longer frame's bars while `openU mark + W ≤ openP t + w`), and
both are proved of it. So `pit_minutes_engine` has no assumption about `ended` left.
-/

namespace Qrp

/-- Moves the mark `done` over the longer frame's `n` bars while the bar at the mark ends by
`limit` (the primary bar's end); `fuel` bounds the steps. -/
def advance (openU : Nat → Nat) (n W limit : Nat) : Nat → Nat → Nat
  | 0, done => done
  | fuel + 1, done =>
    if done < n ∧ openU done + W ≤ limit then advance openU n W limit fuel (done + 1) else done

theorem le_advance (openU : Nat → Nat) (n W limit fuel done : Nat) :
    done ≤ advance openU n W limit fuel done := by
  induction fuel generalizing done with
  | zero => exact Nat.le_refl done
  | succ fuel ih =>
    simp only [advance]
    split
    · exact Nat.le_trans (Nat.le_succ done) (ih (done + 1))
    · exact Nat.le_refl done

/-- Every bar the mark passed ends by `limit`. -/
theorem advance_passed (openU : Nat → Nat) (n W limit fuel done j : Nat)
    (hj : done ≤ j) (hlt : j < advance openU n W limit fuel done) :
    openU j + W ≤ limit := by
  induction fuel generalizing done with
  | zero => simp only [advance] at hlt; omega
  | succ fuel ih =>
    simp only [advance] at hlt
    split at hlt
    · next h =>
      by_cases hd : j = done
      · rw [hd]; exact h.2
      · exact ih (done + 1) (by omega) hlt
    · omega

/-- The engine's count: at each of the primary's bars the mark moves on from where the bar
before left it. -/
def endedCount (openP openU : Nat → Nat) (n w W : Nat) : Nat → Nat
  | 0 => advance openU n W (openP 0 + w) n 0
  | t + 1 => advance openU n W (openP (t + 1) + w) n (endedCount openP openU n w W t)

theorem endedCount_mono (openP openU : Nat → Nat) (n w W s t : Nat) (h : s ≤ t) :
    endedCount openP openU n w W s ≤ endedCount openP openU n w W t := by
  induction t with
  | zero =>
    have : s = 0 := by omega
    rw [this]
    exact Nat.le_refl _
  | succ t ih =>
    by_cases hs : s = t + 1
    · rw [hs]
      exact Nat.le_refl _
    · have h1 := ih (by omega)
      have h2 := le_advance openU n W (openP (t + 1) + w) n (endedCount openP openU n w W t)
      simp only [endedCount]
      omega

/-- A bar of the longer frame the engine counts at the primary's bar `t` ends by the end of
bar `t` (the primary's bars are in order of time). -/
theorem endedCount_ended (openP openU : Nat → Nat) (n w W : Nat)
    (hopen : ∀ s t, s ≤ t → openP s ≤ openP t) (t j : Nat)
    (hj : j < endedCount openP openU n w W t) : openU j + W ≤ openP t + w := by
  induction t with
  | zero => exact advance_passed openU n W (openP 0 + w) n 0 j (Nat.zero_le j) hj
  | succ t ih =>
    by_cases hprev : j < endedCount openP openU n w W t
    · have h1 := ih hprev
      have h2 := hopen t (t + 1) (Nat.le_succ t)
      omega
    · simp only [endedCount] at hj
      exact advance_passed openU n W (openP (t + 1) + w) n _ j (by omega) hj

/-- **Point in time, down to the minutes, with the engine's count.** The primary's bars are
in order of time; nothing else is assumed. Two streams of minutes that are the same before
the end of the primary's bar `t` give the same value at bar `t`. -/
theorem pit_minutes_engine {F V K M : Type} (missing : V)
    (openP openU : Nat → Nat) (n w W : Nat)
    (hopen : ∀ s t, s ≤ t → openP s ≤ openP t)
    (make : F → List M → V)
    (upper : K → Expr F V) (hupper : ∀ k, (upper k).noLead = true)
    (e : Expr (F ⊕ K) V) (he : e.noLead = true)
    (m m' : Nat → M) (t : Nat)
    (hm : ∀ τ, τ < openP t + w → m τ = m' τ) :
    Expr.eval e (joined missing (endedCount openP openU n w W) upper
        (fun f s => barOf (make f) m (openP s) w)
        (fun f j => barOf (make f) m (openU j) W)) t
      = Expr.eval e (joined missing (endedCount openP openU n w W) upper
        (fun f s => barOf (make f) m' (openP s) w)
        (fun f j => barOf (make f) m' (openU j) W)) t :=
  pit_minutes missing (endedCount openP openU n w W) openP openU w W hopen
    (endedCount_mono openP openU n w W) (endedCount_ended openP openU n w W hopen)
    make upper hupper e he m m' t hm

end Qrp
