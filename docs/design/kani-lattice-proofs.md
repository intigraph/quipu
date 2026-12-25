# Kani proofs of the label lattice and the authority chain

**Status:** pilot, complete. `just kani` proves the laws below on the production
functions; CI runs it nightly under a 30-minute budget.

## Result

Kani found two defects that the property tests and unit tests did not. Both are
fixed, and each has an ordinary regression test.

**1. A delegation chain could widen to every graph.** An authority holding `*`
beside a named graph, `{*, a}`, is not the wildcard: it permits only `a`.
Intersecting it with `{*, b}` left the one token they share, which is `*` alone,
and that *is* the wildcard. So two principals who could each write one graph
could, chained, write any graph. With `enforce_authority` on, a write to ROOT
that each principal was refused alone was accepted from the two together
(`two_mixed_wildcard_grants_do_not_open_the_write_path`). The same input broke
associativity.

`Authority::over` now drops a wildcard listed beside named graphs. What a single
principal may do is unchanged.

**2. Trust composition depended on graph order.** For two trust values of equal
rank in one chain, `Trust::meet` kept its left operand, so the reported trust IRI
followed the order in which a dataset listed its graphs. The rank, and therefore
every floor check, was right either way. Ties now resolve to the smaller IRI.

**Why the existing tests missed them.** The authority tests are examples, and
none mixes the wildcard with a named graph. The property tests cover all seven
laws, but only on the freshness axis, where a tie means the values are equal.
Neither miss was bad luck in sampling: the inputs were outside what the tests
could generate.

On freshness, durability, policy, kind and coverage Kani found nothing new.

## What is proved

For each of the five axes (freshness, durability, trust, policy, kind), on the
pair `(value, coverage)`:

| Law | Inputs covered |
|---|---|
| commutative, associative, idempotent | every combination of labels |
| `Coverage::Empty` with no value is the identity | every label |
| never widens; refuses exactly the incomparable; never invents a value | every pair of labels |
| `label(A ∪ B) = label(A) ⊓ label(B)`, through `fold_meet` / `fold_join` | every labelling of three graphs, every pair of datasets over them; **not trust** |
| for trust: folding two graphs is composing their labels | every pair of labels |

For authority:

| Law | Inputs covered |
|---|---|
| the intersection permits a graph exactly when both sides do | every pair |
| commutative, associative, idempotent; wildcard is the identity | every triple |
| an empty authority, and an empty chain, refuse | every graph |
| a chain permits a graph exactly when every link does | every chain of three |
| `over` never builds a wildcard beside a graph, and `intersect` keeps it so | every grant list of three |

`a_widening_meet_is_caught` is the control: the same direction law, on a meet
replaced by `max`, must fail.

## What is assumed

- **Set-valued types use a model.** CBMC cannot unroll the standard B-tree; one
  intersection of two concrete two-element `BTreeSet<String>`s did not finish in
  100 seconds. Under `cfg(kani)` the three source files import a bitmask set
  from `src/proof_set.rs` instead. The function bodies are the shipped ones. An
  ordinary test compares the model with the standard set on all 256 pairs of
  subsets, for every operation used.
- **Names are drawn from a small universe:** the wildcard and three plain names
  for sets, two IRIs and two chains for trust (with every `i64` rank). The code
  only compares names for equality and order, so more names add no new cases.
  That is an argument, not something Kani checked.
- **Three graphs, three links.** The homomorphism and the chain law are bounded.
  The binary laws are not, and with associativity they carry the result to any
  length by induction, on paper.
- **Trust's homomorphism is part proof, part argument.** Its fields are real
  strings, and the direct law over overlapping datasets did not finish in 400
  seconds. Kani proves the fold step and the algebraic laws; the homomorphism
  follows from those on paper.
- **Outside the proofs:** reading labels and grants from the store, floor
  enforcement, and the write gate. The tests cover those.

## Cost

Measured with Kani 0.69.0 on a shared 20-core Linux host, four proofs at a time:
38 harnesses, 9m10s in total, of which 3m09s compiles the crate. The slowest are
trust associativity (182 s) and the homomorphism on policy (125 s). Hosted
runners have not been measured yet; the job stops at 30 minutes and any single
proof at 10.

The job runs nightly and on dispatch, as part of `Extended correctness`. It is
not a pull-request check: it would add a runner slot to every source change to
guard three files. Anyone changing those files should run `just kani`.

## Recommendation: extend to the merge laws, one slot at a time

Yes, with a narrow scope. The three-way decision for one slot in `merge_slots`
(`src/merge3.rs`) has the same shape as the code proved here: small sets, an
optional bound, no I/O. Four laws are worth proving:

1. a side that did not move defers to the other;
2. a flagged slot is held at base;
3. an unflagged two-sided merge never exceeds the bound;
4. swapping `ours` and `theirs` gives the same outcome.

Settle the fourth one first. The merge paper says the operator is commutative
and that a one-sided change always applies. The code deliberately differs: when
only `theirs` moved and its additions exceed the bound, the slot conflicts, and
when only `ours` moved it does not. This comes from reading the code, not from a
proof. The law has to be stated with that exception, and the paper corrected or
scoped to match.

The work is to move the per-slot decision out of the loop into its own function
and to add difference, subset and insertion to the set model. Leave out
`merge_plan`, valid-time handling and anything that parses RDF: strings and maps
are where this pilot spent its time, and Kani would not finish on them.
