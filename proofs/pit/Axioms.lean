import QrpPit

/-! What the theorems rest on. `lake env lean Axioms.lean` prints, for each, the axioms it
uses; the check (`scripts/check.sh proofs`) fails if `sorryAx` is among them. -/

#print axioms Qrp.Expr.pit
#print axioms Qrp.Expr.pit_upTo
#print axioms Qrp.Expr.lead_reads_a_later_bar
#print axioms Qrp.Expr.eval_lag
#print axioms Qrp.pit_frames
#print axioms Qrp.pit_minutes
#print axioms Qrp.pit_minutes_engine
#print axioms Qrp.points_pit
#print axioms Qrp.bar_add_le_of_mem_points
#print axioms Qrp.pointsOfPast_eq
#print axioms Qrp.Model.cases_pass
