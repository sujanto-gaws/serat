# Counting the frontmatter values Serat cannot read

This counts, in your own vault, the frontmatter values that Serat refuses or reads
only in part, by reason. It only reads the vault, sends nothing anywhere, and prints
numbers only: no note name, path, property name, value or error text.

In PowerShell, from the Serat folder:

```powershell
cargo run --quiet --release -p refused-values -- "C:\path\to\vault"
```

The first run builds the tool and takes a few minutes. You may paste what it prints,
from the line "Frontmatter values Serat cannot read" on. Do not paste your command
line, which holds your folder's path.

- It skips what Serat skips. A folder that cannot be listed is skipped without a
  count.
- It does not download online-only files; it says how many notes it did not read.
- A list is counted by its items. One refused item in a list written over several
  lines loses the whole list.
- "False keys" are lines below a value that Serat reads today as properties of their
  own.
- Lines under a key that Serat does not accept are not counted by reason.
- "No space after the first colon", such as `due:2026-01-01`: read today, will be
  reported as unreadable.
- "Possible keys": a line of a quoted or `[...]` value that continues without
  indentation can look like a key, and is then counted as one.
