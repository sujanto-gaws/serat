# Exporting your Dataview queries

This tool copies the Dataview queries of your vault into the Serat repository with
note names, folder names, paths and the text in your queries replaced. It runs on
your computer, only reads your vault, and makes no network request. Nothing leaves
your computer until you commit and push.

You need what you already need to build Serat: the Rust toolchain.

Pick a folder for the private files, outside your vault and outside any copy of a
git repository, for example `C:\Users\you\serat-export`. It holds your real names.
Do not put it in a shared or published place, and keep it: it is the only way back
from a number to a note.

Run both commands from the Serat folder.

If your sync program keeps some notes online only, make the whole vault available
offline first. Reading such a note would otherwise make the sync program download it.

## 1. Export

```
cargo run --release -p dataview-export -- export "C:\path\to\vault" "C:\Users\you\serat-export"
```

It prints counts. Then look at these, in the folder you picked:

1. **`review.txt`**: everything that stays readable in the copies, apart from
   Dataview's own words. That is your field names, numbers, dates and formats. If
   one of them should not be public, add a line `hide THE-WORD` to
   `judgements.txt` and run the command again.
2. **`copies/`**: what would become public. Open a few and read them.
3. **The counts.** Search your vault for `dataview` with any text search. The
   number of `dataview` fences should match. Explain any difference (a block
   shown inside another code block is not a query). Only you can check this.

The "backwards proof" line must read all of all, for example `12 of 12`: each copy,
with your names put back, is your query exactly.

## 2. Publish into the repository

```
cargo run --release -p dataview-export -- publish "C:\Users\you\serat-export" .
```

The first time it copies nothing. It searches the copies for every name in your
vault and every text it replaced.

- If it lists **private text found**, judge each line in `judgements.txt`:
  `keep THE-TEXT` if it may be public (for example a field called `status` when a
  note is also called `status`), or `hide THE-TEXT` and go back to step 1.
- When nothing is left, it prints what stays readable and a code. Run it again with
  `--reviewed CODE`. Only then are the copies written to `bench/compat/dataview/`.

Commit only that folder. Do not paste the list of hits, anything from `private/` or
your text search into a commit message, an issue or a chat.

## Before anything else becomes public

Commit messages, branch and pull request text, and files written from the copies
must use numbers (`q001`) and placeholders only. To check one, save it to a file and
run:

```
cargo run --release -p dataview-export -- check "C:\Users\you\serat-export" "C:\path\to\file-or-folder"
```

Run it on `bench/compat/dataview` again once the SQ versions of your queries are
there.

## Later

- New queries: run step 1 and step 2 again. Old numbers stay.
- Comparing results in Obsidian and Serat: this prints an SQ file with your real
  names put back. What it prints is private.

```
cargo run --release -p dataview-export -- unmap "C:\Users\you\serat-export" bench/compat/dataview/q001.sq
```
