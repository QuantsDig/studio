#!/bin/sh
# The proofs (proofs/pit/, Lean 4): builds them and fails if a theorem rests on `sorry`.
# Needs `lake` and `lean` of the version in proofs/pit/lean-toolchain on the PATH (with
# elan, that file selects the version by itself). Not part of scripts/check.sh: the proofs
# change only when proofs/ or the DSL's functions do, and the workflow `proofs` runs this on
# GitHub when started by hand.
#
#   scripts/check-proofs.sh
set -eu
cd "$(dirname "$0")/../proofs/pit"
if ! command -v lake >/dev/null 2>&1; then
    echo "lake（Lean 4）が見つかりません。elan を入れるか、proofs/pit/lean-toolchain の版の Lean を PATH に置いてください" >&2
    exit 2
fi
lake build
axioms=$(lake env lean Axioms.lean)
echo "$axioms"
if echo "$axioms" | grep -q "sorryAx"; then
    echo "証明に sorry が残っています" >&2
    exit 1
fi
# Every theorem asked about answered, and with nothing beyond Lean's own axioms.
asked=$(grep -c '^#print axioms' Axioms.lean)
answered=$(echo "$axioms" | grep -c "depends on axioms\|does not depend on any axioms")
if [ "$asked" != "$answered" ]; then
    echo "公理の確認が $asked 件中 $answered 件しか返りませんでした" >&2
    exit 1
fi
if echo "$axioms" | grep "depends on axioms" | sed 's/.*depends on axioms: //' | tr -d '[] ' | tr ',' '\n' | grep -v -x -e propext -e Quot.sound -e Classical.choice -e '' | grep -q .; then
    echo "Lean の標準の公理（propext、Quot.sound、Classical.choice）以外に依っています" >&2
    exit 1
fi
# The values the engine is tested against are the ones the model gives now.
if ! lake env lean --run Oracle.lean | cmp -s - oracle.tsv; then
    echo "proofs/pit/oracle.tsv が Oracle.lean の出力と違います。lake env lean --run Oracle.lean > oracle.tsv で作り直してください" >&2
    exit 1
fi
echo "proofs: ok"
