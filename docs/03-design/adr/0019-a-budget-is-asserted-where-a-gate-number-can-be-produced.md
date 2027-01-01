# ADR-0019: A budget is asserted where a gate number can be produced
**Status:** accepted; the second and the third amendment of 2027-01-01 (task #483, the hub-note save; task #477, the wait before the external-change figure) are **proposed and not in force** · **Date:** 2026-11-23 · **Serves:** C-06, NFR-PRF-08, NFR-PRF-04, FR-VLT-04, NFR-PRF-01, NFR-PRF-03
**Honours:** ADR-0013 (when a merge may proceed with a budget red), ADR-0014 (cold start as two terms), ADR-0011 (the watcher path FR-VLT-04 measures), ADR-0008 and ADR-0020 (the save path the second amendment's phases split); RISK-012, RISK-013, RISK-017
**Source:** ruling requested by test-engineer in task #166, on the evidence in `docs/05-testing/nfr-prf-04-gate-quality.md` ("Task #166") and the FR-VLT-04 triage of task #165.

## Context

C-06 says the performance budgets are binding and "enforced in CI against the synthetic vault". NFR-PRF-08 says every budget is asserted in CI and a regression fails the build. Both were written on the premise that a CI runner produces a number that says something about the budget. For two budgets, hosted CI does not.

**The runner can never produce a gate number.** `Environment::gate_eligible()` (`bench/budget/src/env.rs`) is true on Windows only when the real-time scanner is on. All 36 hosted `windows-latest` runs on record (279 to 316) report 2 cores and the scanner OFF. So the harness's own rule says no figure from that runner is a gate number. That is true by construction, and it stays true for as long as the runner image ships that way. `reference-machine.md` said the opposite until task #166 read the logs.

**The runner's own term dominates the figure.** Hosted file I/O costs 15 to 25 times more per note than Linux: a batch of 100 notes takes 2.9 to 4.8 s there against 0.2 s on Linux. NFR-PRF-04 failed in all 20 runs before the #56 merge (`1ec7a9e`, WAL checkpointer off the save path; medians 51.3 to 131.8 s). It passed or was indeterminate in all 16 runs after it (15.9 to 30.2 s). Within a single run after the step, one binary's samples spanned 20.6 to 60.1 s (192 %). FR-VLT-04 passed 3 of 4 runs at 376 to 615 ms against 500 ms. In those runs the watcher delay held at a p95 of 172.9 to 173.6 ms, and the processing tail (p95 205 to 450 ms) moved between runs three minutes apart. In both budgets the runner's own spread is at least the budget's margin, so a hosted verdict is a coin toss.

**No ceiling is derivable yet.** The harness's two-threshold design (`budget-harness.md`) has a regression ceiling, `ci_limit_ms`. Under the straddle rule that ceiling would have to sit above 60.1 s for NFR-PRF-04, which is twice the product limit and above the smallest sample taken before #56. It would catch nothing.

Task #166 shipped a mechanism: `CiAssertion { Always, WhenGateEligible }` on `Budget`, with `Outcome::asserted` and a `REPORT-ONLY` verdict. That mechanism makes C-06's reading a design decision rather than a workflow detail. This ADR states the rule the mechanism implements, so the rule can be checked against the next budget instead of being argued again. It does not live in ADR-0011, which is the queue's drop policy. ADR-0013 is adjacent but separate: it answers *when a red may be merged past*, and this ADR answers *where a budget is asserted at all*.

**This interprets C-06; it does not amend it.** C-06 lives in CLAUDE.md and is the lead's to open, as it was for ADR-0013. In the PRD, C-06 reads "a feature that breaches a budget does not ship until it stops breaching it". That is a statement about shipping. "In CI" is the mechanism the charter chose for it, and this ADR says where that mechanism means something.

## Options considered

1. **Keep asserting the product limit on hosted Windows (`Always`, no ceiling).** This is the letter of C-06. It was rejected because a red there is not actionable and a green is not evidence. Twenty consecutive reds before #56 did not lead to the fix. The fix arrived for another reason, and the reds were explained after the fact. Goal 3 (correctness is provable, not argued) fails both ways. The cost is also borne by every correctness PR, which ADR-0013 would then have to excuse one at a time.
2. **A median-only regression ceiling of about 45 s on hosted Windows, with a change to `determinate()`.** This separates the two groups cleanly (largest post-step median 30.2 s, smallest pre-step median 51.3 s). It was rejected for now, for three reasons:
   - It changes the harness's no-tunable `determinate()` rule for one budget. That rule is the instrument ADR-0013's conditions 2 and 5 rest on.
   - It rests on one day and one image (`20261103`) of post-step data.
   - It has no FR-VLT-04 counterpart: four runs give no percentile to set a ceiling from.

   It stays available as the promotion path below, once there is enough data to derive the ceiling rather than choose it.
3. **Best-of-three re-runs.** Rejected. A p95 budget re-run until one attempt passes asserts the runner's best minute. It is the coin toss `determinate()` exists to refuse, and it still would not make the runner eligible.
4. **Assert where a gate number can be produced; report everywhere else; never stop measuring.** Chosen.

## Decision

**1. The rule.** A budget is enforced where a gate number can be produced. That happens in two places:
- on the reference machine (RM-1, `--profile reference`, scanner on per RISK-012) at each phase gate;
- in CI on any runner the harness rates gate eligible.

A CI job on a runner that cannot produce a gate number reports. It still measures, prints `REPORT-ONLY`, uploads its JSON with `"asserted": false`, and fails the build when the measurement cannot be taken: a missing app, a failed note-count guard, a failed phase-sum check or a digest mismatch. A slow number does not fail it. `REPORT-ONLY` is a verdict, not an error. It is never PASS or FAIL, because a verdict on a figure nothing asserts is F-443's untruth.

**2. Entry into the report-only class is earned per budget, on evidence. It is never the default.** A budget is declared `CiAssertion::WhenGateEligible` only when all three of the following hold, and each is recorded with the runs it came from:
- (a) the CI runner class that runs the job is not gate eligible by `Environment::gate_eligible()`;
- (b) the recorded hosted runs show that the runner's own run-to-run spread, or a term the product does not own (the runner's file I/O), is at least the budget's margin;
- (c) no `ci_limit_ms` ceiling can be derived from those runs.

A budget with a ceiling is `Always`. This is already pinned by `a_when_gate_eligible_budget_has_no_ceiling_and_a_ceiling_means_always`. Today NFR-PRF-04 qualifies. FR-VLT-04 qualifies on the same criteria: (a) the same runner; (b) the watcher delay is fixed at about 173 ms, the processing tail swings 205 to 450 ms p95 between runs minutes apart, and the per-note I/O is 15 to 25 times Linux; (c) four runs give no percentile.

**3. A report-only budget must still be asserted in CI wherever a gate-eligible runner class can run it.** `ubuntu-latest` is gate eligible by the harness's rule. NFR-PRF-04 and FR-VLT-04 therefore each gain a job there, under `--profile ci`, which asserts the product limit. These jobs are a regression gate on Serat's own code: parse, writer and watcher processing. They do not certify the product, which is RM-1's job, and their names say so. A Linux figure is not RM-1's gate figure and is never reported as one. These jobs start as `Always`. If their first hosted runs meet point 2's three conditions, the class can change, but only on that evidence (point 5).

**4. Leaving the class.** A budget leaves the report-only class when either of the following becomes true. It then moves to `CiAssertion::Always` with a `ci_limit_ms`:
- (i) CI gains a gate-eligible Windows runner class, either a self-hosted reference runner or a larger hosted label with the scanner on, with at least 10 runs on which `determinate()` holds;
- (ii) at least 30 runs on hosted Windows after the step, over at least 3 days and 2 image versions, yield a ceiling of 1.5 times the 95th percentile of medians, recorded with the runs it came from.

These are test-engineer's criteria from #166, adopted unchanged. Option 2's `determinate()` change may be proposed then, against that data, as an amendment to this ADR.

**5. NFR-PRF-01 (Serat term) and NFR-PRF-03 stay `Always`.** They are not classed pre-emptively. They have no hosted figure yet, because #164 only just made them measurable. Classifying a budget before its first number is how the class becomes a place to park budgets, and point 2 exists to prevent that. If their first hosted runs come back red, the red is honest, and those runs are the evidence point 2 is judged on.

**6. FR-VLT-04's wiring spec in `nfr-prf-04-gate-quality.md` stands as written:**
- `p1-external-change --assert` prints `REPORT-ONLY` and exits 0 when the runner is not gate eligible;
- the job name says "report-only" and names the reference machine;
- `P1_GATED` gains the same two-way name check;
- best-of-three is rejected.

**`COALESCE_WINDOW` stays at 150 ms.** The window is the design's coalescing: it is why a 100-file `git checkout` arrives as one round and not several. The #165 triage showed it identical in passing and failing runs, so the tail a shorter window would not remove is 200 to 450 ms. Shortening a product constant to buy headroom on a runner that cannot produce a gate number would tune the product to the runner. That is the inverse of goal 3. The window's value is decided by the open question on sync tools (architecture §Open design questions), not by CI headroom. On a quiet machine FR-VLT-04 reads about 180 ms p95, which leaves about 320 ms of margin.

**7. While a budget is report-only on hosted Windows, a PR that changes code on its measured interval carries a gate-eligible figure.** The interval is named by `Budget::interval`. The figure is the point-3 job's line or a `--profile reference` run on any gate-eligible machine, quoted in the PR description. This is CLAUDE.md working agreement 4 applied to the class, and code-reviewer checks it.

**8. What a gate report states.** A gate report has two columns per budget, and they are never merged:
- **CI-asserted:** a job asserted this budget on the gate head and was green, with the runner named.
- **Gate figure:** a determinate, gate-eligible `--profile reference` figure on RM-1, taken on the gate head.

A report-only job counts as **not CI-asserted**. A budget is **enforced for the gate** only if it has a gate figure. A CI assertion is the regression half of C-06 and cannot substitute for the gate figure. A gate figure from a machine other than RM-1 can be cited as supporting evidence but is not the gate figure.

**The P1 gate, applied (task #166's question 4).**

| Budget | CI-asserted | Gate figure (RM-1, scanner on) |
|---|---|---|
| FR-VLT-01, NFR-PRF-06 | `Always` on hosted Windows | Owed. |
| NFR-PRF-01 (Serat term), NFR-PRF-03 | NFR-PRF-03: `Always` on hosted Windows. NFR-PRF-01: none (report-only; point 3 exception, amendment 2026-11-25) | Owed. NFR-PRF-03's 17.01 ms p95 on the Linux container is attested supporting evidence only. |
| NFR-PRF-04, FR-VLT-04 (once #165's wiring lands) | Report-only on hosted Windows; asserted on `ubuntu-latest` once point 3's jobs land | Owed. The 7.9 to 10.8 s rebuild figures are the Linux container's; RM-1's only figure is the P0 27.7 s, scanner off, which is not a gate number. |
| NFR-PRF-02 | Report-only, headless, already | Owed: the WebView2 run. |

Until runners schedule (RISK-013), no budget is CI-asserted on the gate head. **So the P1 gate can count a budget as enforced under C-06 only after its RM-1 scanner-on run, and today that is none of them.** The gate report says so in those words. It does not count a green report-only job, or a Linux figure, as enforcement.

## Consequences

**Positive.**
- C-06 is honoured where honouring it is possible, and the places where it is not are named, mechanical and visible in the job name.
- A red on hosted Windows for these budgets now means "could not measure", which is actionable.
- The class has entry criteria, exit criteria and a test pinning both directions, so it is hard to enter by accident and possible to leave.
- The Linux assertion (point 3) puts a real build-failing regression gate back on the code these budgets time.

**Negative.**
- Between gates, a Windows-only regression in a report-only budget does not fail a PR. The #56-shaped writer stall would have shown up only as a number in a log. Point 7 and the report-only job (still a large-effect detector: it showed the #56 step) are the mitigations, and neither is a build failure.
- The gate now depends on someone running RM-1 with the scanner on at every gate. That cost was always owed by RISK-012, and this ADR makes it unavoidable.

**Risks.**
- The class is the obvious place to put any budget that is red in CI. Point 2's three recorded conditions are the defence, and code-reviewer should refuse a `WhenGateEligible` with no runs cited.
- `gate_eligible()` treats Linux and macOS as eligible unconditionally. That is right for the scanner question it was written for, but it makes point 3's Linux jobs gate-eligible by definition rather than on evidence. If hosted Linux turns out to be noisy for FR-VLT-04 (the triage reproduced the tail on 2 contended cores), point 2 applies to that runner too.

## Objections recorded

**test-engineer** proposed the mechanism and the FR-VLT-04 wiring, and both are adopted unchanged. Their argument against option 2 (one day, one image, a change to `determinate()`) is upheld, and their promotion criteria are adopted unchanged as point 4. They left open whether C-06's letter accepts the reference machine. This ADR answers yes for the gate and no for regressions, and that second half is why point 3 exists.

**rust-core-dev** (#165 triage) said a shorter `COALESCE_WINDOW` "would buy headroom but changes the coalescing" and called that "a design ruling, not a fix". The ruling is to keep 150 ms, for the reasons in point 6.

**Not yet put to a teammate:** point 3 (the Linux asserting jobs) and point 7 (the PR obligation) are the architect's additions in this ruling, and test-engineer should object if hosted Linux cannot carry the 20k vault inside the job's time limit. **The lead** owns C-06. If the lead reads "enforced in CI" as admitting no gate-only budgets, option 2 becomes the fallback, at the costs stated above.

## Tested against

There are two cases, and both produced the rule, which is the weakness to state:
- NFR-PRF-04's 36 hosted runs, which meet point 2 clearly;
- FR-VLT-04's 4 runs, which meet it on thinner data.

The cases that would test it are still to come. One is the first hosted numbers for NFR-PRF-01 and NFR-PRF-03 (point 5): whoever reads them records whether point 2's conditions were met or merely wished for. The other is the first hosted run of point 3's Linux jobs.

## Amendment 2026-11-25 (task #190, proposed by test-engineer, ratified by the architect 2026-11-25)

**Point 5 is superseded for NFR-PRF-01 (Serat term); NFR-PRF-03 stays `Always`.** Point 5 left the first hosted numbers to decide. They arrived in run 427 (main `83b616d`, the first hang-free run after #186): Serat term p95 546.3 ms of 350, n=20, min 237.5, max 711.6, spread 199.6%, scanner OFF, 4 cores, INDETERMINATE. Point 2 judged on that run: (a) not gate eligible, met; (b) the runner's own spread (samples 237.5 to 711.6 ms straddle the 350 ms limit, mean 309.2; platform term p95 709.7) exceeds the margin, met on one run, which is thin; (c) no ceiling is derivable from one run (point 4(ii) wants 30), met. NFR-PRF-01's `prf01-serat-term` job is `CiAssertion::WhenGateEligible` from #190, with its name saying "report-only on hosted windows; asserted on the reference machine".

**Point 3 has a named exception.** A report-only budget gets an asserting CI job on a gate-eligible runner class only if one can run it. Today none can run NFR-PRF-01's Serat term. A gate-eligible Windows runner class (point 4(i)) ends the exception, and the budget then leaves `NO_LINUX_TWIN`: the app-driving jobs build and launch `serat.exe` on windows-latest only, PRD v1.2 bounds the 350 ms to Windows/WebView2 (F-96), and the Linux figure (RM-2) is 1,310.4 ms. The exception is the closed set `NO_LINUX_TWIN` in `bench/budget/src/lib.rs`. A budget in it has no CI job that asserts its product limit, so its gate-report CI-asserted column is "none" and the RM-1 scanner-on run is its only assertion; this is weaker than NFR-PRF-04's position, and ADR-0019 point 7's PR obligation is its mitigation. Entry on one run is provisional: if either of the next two hang-free hosted runs is determinate, point 2(b) was not met and the budget returns to `Always`. Otherwise it leaves only by point 4.

**Unchanged:** the product limit, the frame guard, `determinate()` (no iteration count settles a series whose minimum is below and whose tail is above the limit), point 4's exit criteria, point 8. The job also fails on a hung launch or a frame-gate refusal past #186's retries (point 1's list). In point 8's table, NFR-PRF-01's CI-asserted cell now reads 'none (report-only; point 3 exception)'. NFR-PRF-03 stays `Always`. Whether a budget with no CI assertion of its limit satisfies C-06 is the lead's reading (Objections recorded).

**Objections recorded (amendment).** The lead's reading of C-06: it is NOT satisfied in CI for NFR-PRF-01 while no CI job asserts its limit. The budget counts as enforced only by an RM-1 scanner-on reference run, which is still owed. The P1 gate report lists this as an open gate item, not a pass, until that run exists or a gate-eligible Windows runner class asserts the limit.

## Amendment 2026-11-26 (task #201, architect)

**Point 5, NFR-PRF-03: one checkpoint-overlapped outlier is excused.** NFR-PRF-03 stays `Always`; its all-saves p95 at 50 ms stays asserted (C-06). Evidence: 8 of 14 hosted runs INDETERMINATE, each with exactly one save over 50 ms at p95 13 to 16 ms; of three tagged, two overlapped a checkpoint (442, 447) and one nothing (445); Linux 5 of 6 (#196).

**Rule, `prf03-save-to-index` only.** A straddling series is determinate when exactly one save exceeds the limit, it overlapped a checkpoint (any kind), and the overlapped class has n ≥ 20; the verdict is then the all-saves p95. The class's nearest-rank p95 is the reported bound this guarantees, not a further condition: with one save over, n ≥ 20 puts rank ⌈0.95n⌉ ≤ n − 1 on a save within the limit, and n ≤ 19 puts it at n, the outlier itself, so a save cannot excuse itself (the code checks both; they never disagree). Anything else stays INDETERMINATE, including one unflagged save (one tagged run in seven): nothing attributes it (goal 3) (narrowed by the second amendment below, one case). One is the observed maximum; raising it is an amendment.

**Rejected.** More iterations: at about one outlier per 1,000 saves a larger n straddles more often (Linux 4 of 4 at 2,000 to 3,000). Recurrence within N runs: outliers recur in 3 of 7 tagged runs, so no N separates noise from regression. No change: red in 8 of 14 runs at a quarter of the limit.

**Objections recorded.** test-engineer (#196 item 2) proposed judging without the overlapped class; not adopted: it drops 235 of 1,000 saves (run 447) and could hide a class-wide regression. Not yet put to test-engineer (#205).

## Second amendment 2026-11-26 (task #211, architect; implementation task #213)

**Point 5, NFR-PRF-03: one over-limit save carried by the vault's file I/O is excused, beside the checkpoint excusal above.** NFR-PRF-03 stays `Always`. Its all-saves p95 at 50 ms is still the asserted figure (C-06, NFR-PRF-08). This supersedes the first amendment's "including one unflagged save ... nothing attributes it" for one case only: a save whose phase breakdown (TC-184) puts its time in the vault's file I/O.

**Evidence.** Three hosted `windows-latest` runs carried the phase arrays (4 cores, scanner OFF, `--profile ci`, 1,000 saves each; ci-windows report item (a-5)):
- 453 (`e1c25dc`): PASS, p95 16.0 ms, max 28.4 ms. Phase p95: sync 14.99 ms; every other phase 0.55 ms or less.
- 454 (`192af09`): INDETERMINATE, p95 15.3 ms. One save over the limit, 106.4 ms, of which sync was 105.4 ms (99.1%).
- 455 (`402811a`): INDETERMINATE, p95 15.1 ms. One save over the limit, 134.8 ms: write 43.6 ms, sync 89.4 ms, rename 0.7 ms. That is 66.8% in sync plus rename and 99.2% in write plus sync plus rename (133.7 of 134.8 ms on the one-decimal figures).

Both outliers have `checkpoint=no merge=no`. In both, hash, load, parse, submit and other add up to 1.0 ms or less. None of the three runs had two saves over. Linux agrees (10,000 saves): the over-limit tail is sync up to 93.1 ms and rename up to 37.8 ms, and every other phase is 6 ms or less.

**Why `write` is in the class.** The class was named "sync plus rename" when the conditions were set (#207, ruled before any hosted phase array existed). Run 455 fell between the two outcomes that ruling defined. It missed (a)'s 90% sync-plus-rename share. It also met none of (c)'s triggers: it was not mostly CPU phases or other, and it did not recur within its run. A rule has to decide that gap. The decision rests on what the `write` phase contains, not on which answer passes 455.
- **What `write` contains** (`atomic::write_exclusive` up to its `Write` mark): a directory check, a permissions stat, `create_new` of the temp file (NTFS: an MFT record, a directory-index insert, a `$LogFile` record) and `write_all` of the note's bytes into the cache. It contains no Serat lock (the open-vault and per-path lock waits are in `hash`). The bytes and the hash exist before it starts; its only computation is the temp-name nonce (one hash, nanoseconds), and a name collision retries the create inside `write`. Apart from that nonce, only filesystem syscalls on the vault run in it. The same is true of `sync` and `rename`, and of no other phase.
- **How the 43.6 ms fits that.** A create can wait on NTFS metadata while the volume is flushing. A cached write can be throttled when dirty pages pass the cache manager's limit. Both are the disk. The scanner, which #207 named as `write`'s other explanation and a reason for (c), was OFF on this runner by its own machine line. The CPU work in `write` is a copy of a few kilobytes. Run 455's save also spent 89.4 ms in `sync`, while its CPU phases ran at their usual cost (hash 0.1, load 0.2, parse 0.7 ms). So in that window the volume stalled, not the thread.
- **What would tell the disk from a descheduled runner.** Descheduling would inflate whichever phase happened to be running, so CPU phases would sometimes carry the time. They are under a tenth of a typical save (hash, load, parse and submit p95s of 0.00 to 0.53 ms against a 15 ms sync p95), so something like one outlier in ten or more would be CPU-carried. A disk stall lands only in write, sync or rename. Watching for CPU-carried outliers is what (c)'s trigger already does, and what the remainder bound below enforces sample by sample. A split of `write` into create and `write_all` would separate NTFS metadata waits from cache throttling. It is not needed for this rule and is not ruled.

So the attributed class is **the vault-I/O phases: write, sync and rename**. Effect on the evidence: 454 is excused (106.1 of 106.4 ms, 99.7%) and 455 is excused (133.7 of 134.8 ms on the one-decimal figures, 99.2%). Had the class been sync plus rename only, 454 would be excused and 455 would stay INDETERMINATE.

**Rule, `prf03-save-to-index` only.** A straddling series is determinate when all of the following hold. The verdict is then the all-saves p95, which is the asserted figure.
1. **One outlier in total.** Exactly one save is over the limit. The cap is shared with the checkpoint excusal: a series has at most one excused save, whichever attribution excuses it. That save is excused by the checkpoint rule above, or, failing that, by this one. The checkpoint rule is tried first, so a save that qualifies under both is reported as checkpoint-excused.
2. **Phases are present.** The save has the eight phase values (TC-184). With no phases, for example from an older binary, there is no vault-I/O excusal.
3. **Share.** `(write + sync + rename) / ms ≥ 0.90`, where `ms` is the save's elapsed time. `other` and every unmarked microsecond count against the share. So do hash (lock waits), load, parse and submit.
4. **Remainder.** `ms − (write + sync + rename)` is no more than the all-saves p95. In words: the save's non-I/O part is no slower than an ordinary whole save. For an outlier just over 50 ms the share is the binding bound. For a large outlier the remainder is: a 500 ms save at 90% would otherwise hide 50 ms of parse.
5. **Series size.** The series has n ≥ 20. This is the analogue of the class rule; this attribution has no class. With n ≥ 20 and one save over, rank ⌈0.95n⌉ ≤ n − 1 falls on a save within the limit. So the excused save is never the asserted figure, and a PASS means the all-saves p95 is within the limit. The maximum of the other n − 1 saves is within the limit, because exactly one is over.

The 0.90 was set by the #207 ruling before any hosted array existed, and it is kept. The remainder bound is derived from the series itself and adds no constant.

**Guards kept from the #207 ruling.**
- (i) **The per-save fsync count is pinned by the serat-vault test `atomic::tests::a_save_fsyncs_the_file_in_sync_and_on_unix_the_directory_in_rename_and_nothing_else` (#213; the attribution does not land without it).** The temp file is synced exactly once, in `sync`. On unix the directory is synced exactly once, in `rename`; on Windows it is not synced at all. No fsync runs in `write`. Without this pin, "carried by vault I/O" would quietly mean something else after a change to `atomic.rs`. The test records order only and changes no byte written (C-04, ADR-0008). The attribution must not land without this test.
- (ii) **The cap is shared** (rule 1).
- (iii) **`other` counts against the share** (rule 3).

**The slow-commit tag is kept as reported-only and printed as saturated.** It was set on 999 to 1,000 of 1,000 saves in all three runs, and on about 99% on Linux. It measures a writer turn, and under the benchmark's back-to-back burst a turn lasts while the queue is non-empty. A lower or higher threshold would still be saturated. A tag that discriminates would be a per-commit duration, which is a new measurement in serat-index and is not ruled here. Dropping the tag would change the exit-line contract in serat-app and remove the one signal for a merge that is still running at the end of the window. Instead, any `tag split` line whose without-class has fewer than 20 saves is printed as saturated ("discriminates nothing on this run"). No verdict rule reads any tag except the checkpoint flag.

**Rejected.**
- **Sync plus rename only.** This would excuse a disk stall that lands in `fsync` and refuse the same stall when it lands in `CreateFile`. The phase boundary is a mark the code chose, not a line between Serat's code and the disk.
- **Every phase, i.e. "one outlier excused".** That is no attribution at all. A CPU-carried outlier (parse, hash's lock wait) is exactly what goal 3 must not excuse.
- **Option (c)** (RISK-017's "tails do not hold" accepted until a gate-eligible runner). None of its triggers fired.
- **Option (b)** (profile changes). It does not remove a disk stall.
- **More iterations.** Rejected in the first amendment for the same reason.
- **Dropping the slow-commit tag, or a new threshold for it.** See above.

**Consequences.**
- Positive: on this evidence, every recorded hosted INDETERMINATE since the phase arrays (454, 455) becomes a PASS with its attribution printed. The verdict is still the all-saves p95. A regression in Serat's code shows up as a p95 shift, a second outlier, or an outlier carried by CPU phases, and all three still fail or stay INDETERMINATE.
- Negative: an excused save is now one the vault's disk carried, not one the index caused. A regression that adds I/O to every save is caught by the p95 and by the fsync pin. A regression that adds rare I/O to one save in a thousand would be excused once per run. On RM-1 with the scanner on, a scanner stall in `write` or `rename` is excused under the same cap. The gate figure is still the all-saves p95 (point 8), so this changes determinacy, not the number.
- Risk: the 90% is a threshold, not a derivation. Raising the cap or adding a phase is an amendment.

**What a hosted run must show (after #213 lands).**
- Every excused save names its attribution, and every vault-I/O excusal prints its share and remainder.
- The all-saves p95 stays in the 13 to 16 ms range recorded so far.
- The rule is reopened toward (c), by amendment, if either of these happens:
  - an over-limit save is mostly in hash, load, parse, submit or other;
  - two or more saves are over the limit in one run, in more than one run out of ten.

**Objections recorded.**
- **test-engineer**, in #207's recommendation, proposed sync plus rename and read "`write` carrying it" as the scanner, so as support for (c). Not adopted, for two reasons: the scanner was OFF on these runs, and 455 is carried by `sync`, not `write`. Not yet put to test-engineer: #213 is that exchange. If test-engineer objects, the fallback is sync plus rename, at the cost that 455's shape stays INDETERMINATE.
- **rust-core-dev** owns serat-vault, where the fsync pin lives. Its review of the pin is part of #213.
- RISK-017's impact text ("INDETERMINATE when ... the outlier is unflagged") becomes partly stale when #213 lands. That text is product-analyst's and the lead's to change.

## Amendment 2026-12-25 (task #297, architect): a budget row that is red for a breach already on main

**Serves:** C-06, NFR-PRF-08, NFR-PRF-05. **Honours:** ADR-0013.

**The question.** A new job can show that code already on `main` breaches a budget. The job adds a measurement and causes nothing. Wired into the gate, it blocks every merge until the fix lands, including unrelated ones. Left out, nothing guards the rows that pass.

**Decision.** The unit is the **row** (one asserted shape or scenario), not the job. A job's passing rows assert inside `gate.needs` from its first merge. A row may assert in a second job outside `gate.needs`, its **owed list**, only while all of these hold:

1. **The breach is already on `main`** and the PR that adds the row changes no product code.
2. **It is not noise:** the row's median is over the limit in two separate sittings, both recorded with their conditions, and **at least one is a hosted run or a run the harness calls determinate**. Two sittings on a loaded machine can agree and both be the load. Until it has that sitting a row is a **candidate**: it is listed with whoever is to measure it. It asserts in the owed job **on the branch that adds it**, and its first hosted sitting there settles it before that branch merges: median over the limit, it is owed; otherwise it goes to the gated job. No candidate reaches `main`. A row that misses only at p95 stays gated and is judged by point 2.
3. **A live task owns it**, either to fix it or to rule on the requirement. The list is a closed constant in the bench code, and each entry names its task and its figures.
4. **It still asserts.** The owed job fails while a row misses. It has no `continue-on-error` and never prints `REPORT-ONLY`: this is not point 2's class, whose reason is the runner. Here the reason is the product.

**How it ends.** The owning task's PR moves the row back into the gated job and must be green there. Where the owner is a ruling, the row then follows the PRD's new text. Every gate report lists the owed rows as red, and **no phase gate is GO while the list has an entry.** If the owning task closes without the fix, a new owner is named in the same change, or the rows go back to the gated job.

**ADR-0013 is unchanged, condition 4 included.** It governs a change to the product. This rule covers only a change that adds a measurement.
- A row that was green can never be listed. The change that turned it red is judged by ADR-0013, all five conditions.
- An unrelated PR is not blocked by an owed row. A PR that changes code on an owed row's measured interval shows by a same-session A/B that the row is no slower. If it is slower, ADR-0013 applies in full, so a feature waits.

**Rejected.**
- **Wire every row at once.** It is C-06's letter, but it stops unrelated correctness fixes for a breach they did not cause, which is ADR-0013's rejected option 2. It also rewards leaving a slow shape out of the job.
- **Keep the whole job outside the gate until the fix.** Simpler, and first proposed. It would leave every passing shape unguarded for as long as one is slow.

**Risk.** The list is a place to park budgets. Conditions 2 and 3 and the phase-gate rule are the defence, and code-reviewer refuses an entry without its figures.

**Objections recorded.** None yet. test-engineer owns the job and has not been asked whether splitting it costs too much runner time. C-06 is the lead's to read, and the lead asked for this ruling.

## Amendment 2027-01-01 (task #480, architect): which program a gate figure comes from

**Serves:** NFR-PRF-02, NFR-PRF-08, C-06, NFR-SEC-01. **Honours:** ADR-0014 (the start is timed on the program as it ships).

**The gap.** This ADR says on which computer, in which profile and under which conditions a gate figure is taken. It does not say of which program. `budget-harness.md` says that the program the budget jobs start is the shipped build and must stay so, and names ADR-0017 for it, which has no such rule.

**Decision.**

1. **Where a budget is measured by starting Serat, the program is the shipped build:** `serat`, in the release profile, with no feature that a release does not have. A program built from `serat-app` counts as Serat here. So `editor_ipc_bridge` is report-only and gives no gate figure. Budgets that a bench program measures on a crate directly, without starting Serat, are not touched by this. The bare window of NFR-PRF-02's part A is such a bench program too, although it measures the page's bundle and not a crate.
2. **One exception: part B of the NFR-PRF-02 run** (architecture §9.3, *The run on the reference machine*). Its figure may come from `serat-attach`, which is Serat with one more browser argument and is never shipped. The shipped program cannot be measured there: it opens no port, and must not, and the variable of WebView2 that could open one had no effect in the trial of run 53210621933.
3. **The exception holds only if all of these do:**
   - the three proofs in §9.3 that the two programs differ in that argument only: in the source, in the files that are measured, and in the command lines while running;
   - part B's own control arms, in the window of `serat-attach`, at their bars;
   - the measured window in front during every control arm and every case;
   - a run is repeated only because the window was not in front or Windows says that the screen's rate changed, at most twice on one commit for each arm or case, and the first run that is not rejected counts, whatever its figure. This is not the best of three that this ADR rejects, and the gate report names every rejection;
   - the result and the gate report name the sister program.

   If one is missing, part B has no gate figure, and NFR-PRF-02 has none either.
4. **It is no precedent.** Another budget that wants a program other than the shipped one needs an amendment of its own, with its own reason why the shipped program cannot be measured.

**This tightens.** Until now nothing here named the program, and the PRD's text for NFR-PRF-02 names none. Cases, numbers of keys and the 95% are as before. To drop one of the conditions in 3 would loosen a rule, and that is the owner's decision.

**Rejected:** a figure from the bare window alone, which shows nothing of what Serat does beside the typing; and a recorder in the shipped page, which would be a hook in every release. Two more are in §9.3.

**Objections recorded.** code-reviewer asked for this amendment, so that the exception is not taken for a rule, and for the control arms, without which part B could pass falsely. Both upheld. tauri-app-dev and test-engineer have not been asked; task #486 is that exchange.

## Note 2026-12-25 (task #242, test-engineer): eligibility of the two P2 jobs

No decision changes. **Serves:** NFR-PRF-05, NFR-PRF-09.

**`prf05-query-shapes` is `Always` on ubuntu-latest and windows-latest.** Entry into the report-only class needs all of point 2's conditions from recorded hosted runs, and this job has none. (a) is on record for hosted windows-latest (scanner off). It is false on ubuntu-latest, which `Environment::gate_eligible()` rates eligible, so report-only is not available there. (b) and (c) are shown for neither runner. A red first windows run is judged under point 2 on its own figures. No row is owed: every asserted shape, p95-only misses included, is in `prf05-query-shapes`.

**`prf09-extraction` asserts nothing because there is no limit to assert**, not because it is in the report-only class. It fails when a measurement cannot be taken. It gains an assertion when the PRD states a threshold. It runs on ubuntu-latest only, the one platform where a worker can be confined.

## Second amendment 2027-01-01 (task #483, architect): how the hub-note save is judged. PROPOSED, waiting for the owner

**Status:** proposed, not in force. The first amendment of that day (task #480, which program is measured) is a separate matter and does not depend on this one. To loosen a rule by which a budget is judged is the owner's decision. Until the answer, the rule in force applies: a run with saves on both sides of the limit has decided nothing. **Serves:** NFR-PRF-03, NFR-PRF-08, C-06. **Honours:** ADR-0001 and ADR-0011 (the one writer, and the checkpoints beside it).

**The question.** NFR-PRF-03 asks for 50 ms at p95 over 1,000 saves, in two scenarios, and the worse one counts. One of them is the note with the most links to it, saved 1,000 times with a second between saves. `p1-save-tail` measures it, and nothing judges it. Point 8 accepts only a "determinate" figure. May this scenario be judged by its p95 when a few saves are above 50 ms?

**Evidence: run 3 of task #62** (`docs/05-testing/p1-save-tail-2026-11.md`; 2026-11-23, 6655230, Linux container, 4 cores, no other build running). It is the only run on a quiet computer.
- p50 11.54 ms, **p95 17.01 ms**, longest 148.86 ms. How many saves were above 50 ms was not written down; it is at least one and at most 50.
- The longest was save 9. 133.6 ms of it were statements in a transaction of 4,043 frames, with 0.2% foreign processor time. The report calls it the first merge of the search index.
- Of the 50 slowest saves 45 had such a merge, and none a checkpoint.
- So a long save now and then is Serat's own work and comes back in every run. It is not noise of the computer.

**What it means for a user.** The note is on the disk before this clock starts, and typing does not wait for it. After a long save, search and backlinks are behind by that much once.

**Outcome A: the p95 alone** (the architect's recommendation).
- The run is within the limit if the p95 of the 1,000 saves is at most 50 ms, so if at most 50 saves are above it. The 50 ms and the PRD do not change.
- For this scenario "determinate" in point 8 then means: all 1,000 saves were measured, at the 1 s gap, on the 20k vault, and the computer was quiet. Saves on both sides of 50 ms no longer make it undecided.
- Every report gives the number of saves above 50 ms and the longest one beside the p95.
- *For it:* it is what the PRD's words say, and FR-VLT-04 is judged this way. With 1,000 saves one slow save cannot move the p95, which is the fault that the rule in force protects against in a short series.
- *Against it:* up to 50 saves in 1,000 may take any time at all, and the run is still green. The printed count and the longest save show it, but nothing fails.

**Outcome B: the rule in force, with its one excused save.**
- The amendments of 2026-11-26 are extended from `prf03-save-to-index` to this scenario, word for word: one save above 50 ms is excused if it overlapped a checkpoint and at least 20 saves of the run did, or if the vault's files took the time. Two or more leave the run undecided.
- **Run 3 would then be undecided.** Its longest save had neither cause, no save of that run overlapped a checkpoint, and a merge is not an excuse in that rule. The file excuse can never apply here, because `p1-save-tail` has no phases for writing the note's file.
- *For it:* no save above 50 ms goes by without a cause that is not Serat's work.
- *Against it:* on this evidence the scenario would probably stay undecided on the reference computer too, and with it the P1 figure for NFR-PRF-03. First the merge would have to leave the save, for example into idle time on the writer's own thread (architecture §3.1.1). That is a change to the index writer, not planned and not measured.

**Not proposed:** a third excuse, for a save that carries a merge. 45 of the 50 slowest had one, and merges ran during 874 of the 1,000 saves, so it would excuse nearly everything.

**If hosted Linux proves too noisy** (either outcome). The Linux job of point 3 asserts once the owner has answered. If two of its first ten runs on `main` are red and the commits did not touch the save path, the job prints its figures and asserts no more, with those runs recorded here. Point 2 cannot give that by itself, since its condition (a) is never true for a computer that the harness rates as eligible; so this amendment allows it for this one job. Two in ten is a chosen number. The gate figure is not affected: it comes from the reference computer only.

**What is built before the answer** (task #485): the number of saves above 50 ms with their causes, the p95, the longest save and the number that overlapped a checkpoint are printed. The verdict is made in one function by the rule in force: within if no save is above 50 ms, over if all are, and otherwise undecided. The answer changes only the last of these (architecture §3.1.1). A run on the reference computer can be read under either outcome afterwards.

**Objections recorded.** code-reviewer, who refused the first text: the rule stood in `architecture.md`, and a wider excuse is an amendment of this ADR. Upheld. test-engineer has not been asked yet; task #485 is that exchange.

**The owner's answer:** none yet.

## Third amendment 2027-01-01 (task #477, architect): may the external-change figure wait for the checkpoint after a rebuild? PROPOSED, waiting for the owner

Serves FR-VLT-04 and NFR-PRF-08; RISK-017.

**The question.** `p1-external-change` builds the index and makes its first edit about a second later. In the hosted Windows trial 53210624449 that measured nothing: after 10 s the first change was not in the index, a checkpoint had been running for 10.1 s with the writer idle, and the consumer had been in its lookup for 9.8 s. That the checkpoint held up the lookup is an inference, not shown. The owner's script was therefore given `--quiesce-checkpointer`: it waits until no checkpoint has run for 3 s, for at most 180 s, and only then makes the first edit. The CI jobs do not wait.

**This is a loosening, so the owner decides it.** The 500 ms, the p95 and the 100 changes stay. But a computer on which a change right after the rebuild takes ten seconds has no passing run today, and would have one with the wait. For the wait speaks that the PRD says "with a warm index". Against it: no document says that "warm" means "after the checkpoint", and both CI jobs measure without the wait.

**In force until the owner has answered:**
1. **The gate figure is the run without the wait,** with the arguments of the CI jobs: `--vault 20k --single 100 --batches 20 --assert`. The script runs it first.
2. **Then the script runs the part once more with the wait,** whatever the first run said. That run is reported and judges nothing.
3. If the first run is within 500 ms, FR-VLT-04 is met and the owner need not be asked. If it is over, the limit is missed. If it ends because a change was not seen within 10 s, there is no figure and FR-VLT-04 stays open. The report then says "a change took longer than 10 s", and not only "could not measure", because that is what a user would have seen.

**What the run with the wait must report,** in the result file and beside its figure in any report:
- **How long the wait was,** without the 3 s of quiet. More than 10 s, the time after which the harness gives up on a single change, is a finding of its own under RISK-017 and comes to the architect with the checkpointer line. It fails nothing.
- **A wait that reaches 180 s** gives no figure, and is the same finding. The 180 s may not be raised to get one.
- **How many checkpoints ran during the 100 changes.** The wait is meant to leave out the one after the rebuild and not the ordinary ones, which the edits themselves cause: 23 in the series and 12 changes of 100 overlapping one, on Linux (`docs/05-testing/reports/fr-vlt-04-windows-tail-triage.md`). With none, the run does not show the ordinary case and may not be used as the gate figure under outcome A.

**The time right after a rebuild is measured too, as a report-only figure.** In the run with the wait, one change is made where the run without it would make its first, and before the wait. Its time until it is visible is printed with its phases. It has up to 180 s, so that there is a number where the run in force gives up. It is in no percentile. No requirement has a limit for it, and this amendment sets none. If it is above 10 s on the reference computer, the product-analyst is asked whether one is needed: a change in the first seconds after the first index build is rare, but a user can make it.

**The owner's choice:**
- **Outcome A (the architect's recommendation): the run with the wait gives the gate figure,** under the three conditions above, and "warm" is then written into FR-VLT-04 as "after the checkpoint that follows the index build". *For it:* the limit is about a change in daily use, and the harness builds a whole index only to have one. *Against it:* the first seconds after a build have no limit, only a printed number.
- **Outcome B: the run without the wait stays the gate figure.** *For it:* nothing is left out. *Against it:* one checkpoint after a rebuild can leave the requirement without a figure, whatever daily use is like.

**The CI jobs stay as they are,** without the wait. They are regression checks (point 3).

**What changes for the test-engineer** (not built; `bench/budget` and the owner's script, 61fc5a5):
1. `external-change` loses `--quiesce-checkpointer` in both argument lists, and stays the judged part.
2. A new part `external-change-after-wait`, reported only: `--quiesce-checkpointer` and the single change before it. The batches and deletions may be left out if the harness can do without them.
3. The harness prints the wait without the 3 s, the time of the first change and the number of checkpoints during the 100 changes, on standard output, so that the result file has them.
4. An end at the 10 s limit says "a change took longer than 10 s" in the script's summary.
5. `owner-gate-run.md`: the paragraph on the wait, the parts table and the estimate (about 8 minutes more).
6. Tests: the run with the wait never asserts, also with `--assert`; the change before the wait is in no percentile; a wait that reaches its limit exits 2 and names the time; a run without the flag behaves as before.

**Objections recorded.** test-engineer, for the wait: FR-VLT-04 speaks of a warm index, and no requirement covers the first seconds. Taken up as outcome A. Not followed is that the script may already judge by it: that is the owner's to allow.

**The owner's answer:** none yet.
