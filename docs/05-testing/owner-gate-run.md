# The gate run on the reference computer

Serves task #477: NFR-PRF-01..06, NFR-PRF-08, FR-VLT-01, FR-VLT-04 (ADR-0019). Script:
[`bench/budget/owner-gate-run.ps1`](../../bench/budget/owner-gate-run.ps1). The computer and its
protocol are in [reference-machine.md](reference-machine.md).

For the owner. One command takes the speed figures that a gate needs from this computer. Run it
when you are asked to, with the commit you are given.

## Before you start

1. Plug in the mains adapter. Leave the power plan as it was for earlier runs.
2. Turn real-time protection **on**: Windows Security, Virus and threat protection, Manage
   settings. The script does not do this and needs no administrator rights.
3. Close Serat and other programs, above all any whose window stays on top of others (a clock, a
   meter, a video in a small window): it could cover a window that is being measured. Pause
   anything that syncs, updates or compiles.
4. Keep at least 20 GB free on the drive that holds the Serat folder.
5. Set aside about two and a quarter hours. About 10 to 20 minutes of that is building, the rest is measuring
   (an estimate: the script has not yet run on this computer. A hosted runner needed 34 minutes of
   measuring where 66 were estimated, before `hub-save` was added). Do not use the computer, close
   the lid or lock the screen. Windows of Serat open and close by themselves.

## The command

In PowerShell, in the Serat folder, with the commit you were given:

```powershell
git fetch
git checkout <commit>
powershell -ExecutionPolicy Bypass -File bench\budget\owner-gate-run.ps1 -Commit <commit>
```

`-ExecutionPolicy Bypass` holds for that one command only.

If it says **Stopped:**, do what the sentence says and run the same command again. Finished parts
are skipped. The same holds after a power cut or Ctrl+C.

Each part ends in one of these, with the harness's exit code:

| It says | It means |
|---|---|
| within the limit | the harness passed it |
| MISSED the limit | measured, and over |
| UNDECIDED | the samples fall on both sides of the limit; not a pass, and nothing for you to do |
| NOT VALID | measured, but the harness refuses the run, and says why |
| reported, not judged | no limit is asserted |
| COULD NOT MEASURE | no figure; the part is run again the next time |

All but the last are finished parts: they are not run again by themselves. **Send the file as it is,
whatever it says,** UNDECIDED and MISSED included: we will say whether a second run is needed.
To run one again when asked, add `-Only <part>`; every attempt stays in the file.

## What to send

The file `serat-gate-run.json` at the top of the Serat folder, and nothing else. It holds the
commit, each part's verdict, times and output, and facts about the computer. Folder paths, your
user name and the computer name are removed, but open the file and look before you send it. The
folder `bench\out\owner-gate` holds the raw logs, which do name folders: do not send it.

Afterwards put real-time protection back as you keep it. `bench\out\owner-gate`, `bench\vaults`
and `target` may be deleted.

## What the script touches

**Not touched: your own Serat.** Not your vault, not the vault Serat remembers, not your settings,
not its web view data, and no window of yours is closed. If Serat is running, the script stops and
asks you to close it yourself.

- It measures on made-up vaults in `bench\vaults`.
- It starts Serat with a settings folder and a web view folder of its own, inside
  `bench\out\owner-gate\profile` (another `USERPROFILE` and `WEBVIEW2_USER_DATA_FOLDER`, for the
  started process only). Before the first figure it checks that Serat reads that settings folder.
  If it does not, the parts that start Serat are not run.
- It does not run as administrator: WebView2 might then ignore the folder it is given.
- Written to: this checkout, the temporary folder, and cargo's folder for downloaded libraries.
- It changes no Windows setting. While it runs it asks Windows to stay awake.
- It sends nothing anywhere.

## The parts

In this order. The verdicts, limits and sample counts are those of the harnesses that
`.github/workflows/budgets.yml` runs; where a harness takes a profile it is `reference`.

| Part | Gate | Serves | Judged |
|---|---|---|---|
| `serat-term`, `cold-start` | P1 | NFR-PRF-01 | by the harness |
| `save-to-index` | P1 | NFR-PRF-03 | by the harness |
| `hub-save` (about 19 minutes) | P1 | NFR-PRF-03 | by the harness; see below |
| `rebuild` | P1 | NFR-PRF-04 | by the harness |
| `external-change` | P1 | FR-VLT-04 | by the harness |
| `file-tree` | P1 | FR-VLT-01 (Rust side) | by the harness |
| `switcher-20k` | P1 | NFR-PRF-06 | by the harness |
| `switcher-50k`, `read-paths` | P1 | NFR-PRF-06, FR-NAV-02, NFR-PRF-03 | reported only |
| `query-shapes` | P2 | NFR-PRF-05 | by the harness |
| `range-scan` | P2 | NFR-PRF-05, FR-STR-05 | by the harness |
| `tag-index-save` | P2 | NFR-PRF-03, NFR-PRF-05 | reported only |

`external-change` waits, before its first edit, until the index it has just built has been written
through to its file (at most three minutes; the wait is printed and is in no figure). FR-VLT-04 is
stated for a warm index. It does not show how long a change takes in the first seconds after an
index has been built.

`hub-save` saves the most linked-to note 1,000 times, a second apart. It and `save-to-index` are
NFR-PRF-03's two scenarios, and the worse is the figure. None above 50 ms is within the limit and
every save above it is a miss. Saves on both sides are **UNDECIDED** and wait for the owner's
answer to ADR-0019's proposed amendment; the file holds the p95, each save above 50 ms with its
phases, and how many saves overlapped a checkpoint, so the run need not be repeated for it. The
result is kept whatever it says.

Before each part the script runs the `environment` program and waits, up to five minutes, while
the scanner is off, the computer is on battery, something compiles or the processor is more than
20% loaded. The 20% is the script's own precondition, not a budget. The conditions before and
after each part are in the result file. A part during which the scanner or the mains was lost is
marked as not a gate figure and is run again next time.

## When the typing run may be repeated

For the typing measurement (NFR-PRF-02), which is **not in the script yet**. These rules are to be
built with it (task #480, `architecture.md` §9.3):

- The script repeats an arm or a case by itself, and only because the measured window was not in
  front or Windows says that the screen's rate changed. If only the page's own rate moved, there is
  no valid figure ("the page did not keep up") and nothing is repeated.
- The first run that is not rejected counts, whatever its figure.
- At most two rejections for each arm or case on one commit, counted from the result file, so that
  `-Only` and `-Restart` do not reset them; `-Restart` carries them into the new file.

## What this run does not give

| Figure | Why |
|---|---|
| **NFR-PRF-02 in WebView2** (P1 and P2 gates) | The typing run is not in this script yet. Its first half is being tried on hosted Windows (task #480); its second needs a program that is not built (task #486). Headless Chromium or Edge is not the gate figure, so none is run |
| NFR-PRF-09 extraction | The harness runs on Linux only; there is no limit yet |
| NFR-PRF-03's large-note scenario (reported) | It needs a fixture that `p1-save-tail` is not given by any job |
| NFR-PRF-07 memory | A P4 requirement |
| The grouped rollup shapes of task #332 | That work is not on `main`. Once it is merged, `query-shapes` measures what its harness then holds, with no change here |
| The P1 and P2 protocols' checks by a person | A week in Serat, the demonstrations and the network capture of NFR-SEC-01 ([p1-gate-protocol.md](p1-gate-protocol.md), [p2-gate-protocol.md](p2-gate-protocol.md)) |

## Trying the script on a hosted runner

Dispatch `budgets.yml` with `owner_gate_run` on (and `owner_gate_sample` for a short run). It runs
the script twice under Windows PowerShell 5.1 with `-Rehearsal`, which reports a wrong condition
and goes on, and marks the file as not gate figures. Before the second start the job takes one
part (`range-scan`) out of the result file, and fails unless only what was left is run. It gates nothing, and every other job of the
workflow is skipped. With `prf01_diagnostic` or `prf01_split` also set, the run only says so
and fails.

A hosted run cannot show these, which are untried until the first run on the reference computer:
the stops for scanner, battery, load and a running Serat; the wait for a quiet processor; the
request to stay awake; carrying on after an interruption; the time estimates; a real desktop with
a screen; and anything that depends on real-time protection being on.
