# Exporting your Dataview queries

This tool copies the Dataview queries of your vault into the Serat repository with
note names, folder names, paths and the text in your queries replaced by numbered
names such as `Name0017`. It keeps as little of the originals as it can, but the
copies still show which texts are the same, which differ only in capitals, how
many folders a path has, and, for a text that a query searches for, where it stands
as whole words in another text of that query and whether it has a non-ASCII
letter. `review.txt` lists where one placeholder stands inside another. It runs on your computer, only reads your vault, and
sends nothing anywhere. Nothing leaves your computer until you commit and push.
(The first build may download Rust libraries.)

You need what you already need to build Serat: the Rust toolchain.

Pick a folder for the private files, outside your vault, outside any other
Obsidian vault and outside any copy of a git repository, for example
`C:\Users\you\serat-export`. It holds your real names. Do not put it in a shared
or synced place, and keep it: it is the only way back from a number to a note.

Run the commands from the Serat folder, in PowerShell.

**First make the whole vault available on this computer** if your sync program
keeps some notes online only. The tool cannot tell that a OneDrive or Dropbox
file is online only, and reading it makes the sync program download it. iCloud
files that are not here are skipped and reported.

**The tool's messages can show your real file names and text.** Do not paste its
output, or its error messages, into an issue, a chat or a commit message.

## 1. Export

```
cargo run --release -p dataview-export -- export "C:\path\to\vault" "C:\Users\you\serat-export"
```

It prints counts. Then, in the folder you picked:

1. **Read `review.txt`, every line.** It lists what stays readable in the copies
   apart from Dataview's own words: field names, numbers, dates, formats and
   symbols. A line marked `SHARES A WORD WITH A VAULT NAME` needs a close look.
   If something should not be public and it is one word or number, add
   `hide THE-WORD` to `judgements.txt` and run the command again. If it is not one
   word (for example a sentence that was taken for field names), do not publish.
   The questions at the end are places where a copy may no longer mean what your
   query meant, for example where you search for part of a name. Tell the test
   engineer the query numbers, without names.
2. **Open some of `copies/`.** That is what would become public.
3. **Check that no query was missed.** Count the `dataview` fence lines yourself:

```
(Get-ChildItem "C:\path\to\vault" -Recurse -File -Filter *.md |
  Select-String -CaseSensitive '^[\s>*+-]*(```+|~~~+)\s*dataview(\s|$)' |
  Measure-Object).Count
```

   It should equal `dataview fence lines by plain text search` in the summary, and
   `dataview blocks` should equal it too, less the blocks you show inside another
   code block as examples (Canvas cards are not in your count). Then count the
   inline expressions:

```
(Get-ChildItem "C:\path\to\vault" -Recurse -File -Filter *.md |
  Select-String -SimpleMatch -AllMatches '`=' |
  ForEach-Object { $_.Matches.Count } | Measure-Object -Sum).Sum
```

   Compare with `inline DQL expressions`. If you changed Dataview's inline prefix,
   search for yours. Folders whose name starts with a dot, such as `.trash`, are not
   read by the tool. Explain any difference. Only you can do this.

The `backwards proof` line must read all of all, for example `12 of 12`: each
copy, with your names put back, is your query as it stands in the note.

The export stops, and writes no copy, if a `dataview` block is never closed or
holds another code fence. Close the block in the note it names. A block whose
closing line was lost and that runs into a later bare fence cannot be detected:
its text would show in `review.txt` as field names, which is why you read it all.

## 2. Publish into the repository

```
cargo run --release -p dataview-export -- publish "C:\Users\you\serat-export" .
```

The first time it copies nothing. It searches the copies for every name in your
vault as it is now, every word of three letters or more in those names, and every
text it replaced.

- If it lists **private text found**, judge each line in `judgements.txt`:
  `keep THE-TEXT` (the text on the left) if it may be public anywhere, for example
  a field called `status` when a note is also called `status`; or `hide THE-WORD`
  (the whole word on the right) and go back to step 1. A large vault can give many
  hits on ordinary words.
- When nothing is left, it prints what stays readable and a code. Read it, then run
  the same command with that code:

```
cargo run --release -p dataview-export -- publish "C:\Users\you\serat-export" . --reviewed 1a2b3c4d
```

Only now are the copies written to `bench\compat\dataview\`. Commit that folder
and nothing else:

```
git checkout -b dataview-copies
git add bench/compat/dataview
git status
git commit -m "test: add the Dataview query copies"
git push -u origin dataview-copies
```

Before `git commit`, `git status` must list only files under
`bench/compat/dataview/` to be committed.

## Before anything else becomes public

Commit messages, branch names, pull request text and files written from the copies
must use numbers (`q001`) and placeholders only. To check one, save it to a file
and run:

```
cargo run --release -p dataview-export -- check "C:\Users\you\serat-export" "C:\path\to\file-or-folder"
```

Run it on `bench\compat\dataview` again once the SQ versions of your queries are
there.

## When `check` reports something

- In a text you wrote (a commit message, a pull request, a note to someone):
  replace the name with its number or placeholder and run `check` again.
- In an SQ file: do not edit it. Tell the test engineer the file number only, for
  example `q012.sq`, without the name.
- Use `keep THE-TEXT` only if the word may be public everywhere, not just in the
  file at hand. One `keep` covers every name that can be written as that text,
  ignoring capitals and accents (`keep muller` covers `Müller` and `Muller`,
  `keep soren` covers `Søren` and `Sören`), but not another name that only shares a
  spelling with one of them (`Mueller` stays reported).

## What the search cannot see

A clean result is not proof. It does not find:

- a name misspelt, abbreviated, translated, or broken in the middle of a word by a
  new line or a hyphen;
- a name of one or two ASCII characters inside a longer word, or an ASCII word of
  fewer than three letters taken from a longer name;
- a name transliterated in a way other than dropping accents or writing `ä ö ü å ø`
  as `ae oe ue aa oe`;
- private text that is no note, folder, alias, title or tag name and was not in a
  query: a person or project you only mention in the body of a note;
- names that are only inside a linked folder or a file that could not be read;
- look-alike letters from another alphabet, pictures, or files that are not text.

It reads UTF-8 and UTF-16 (what `>` writes in Windows PowerShell 5.1) and refuses
anything else. If it warns that the vault is not where it was, the result is not a
clean one: run `export` again on the vault.

## Later

- New or changed queries: run step 1 and step 2 again. Old numbers stay. A changed
  query gets a new number.
- If `publish` says published copies belong to queries your vault no longer has,
  remove each one it names (`git rm bench/compat/dataview/q012.dql`), tell the
  test engineer the numbers, and run `publish` again.
- Comparing results in Obsidian and Serat: this prints an SQ file with your real
  names put back. What it prints is private.

```
cargo run --release -p dataview-export -- unmap "C:\Users\you\serat-export" bench/compat/dataview/q001.sq
```
