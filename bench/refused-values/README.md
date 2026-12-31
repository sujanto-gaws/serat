# Counting the frontmatter values Serat cannot read

This counts, in your own vault, the frontmatter values that Serat refuses or reads
only in part, by reason. It only reads the vault, sends nothing anywhere, and prints
numbers only: no note name, path, property name, value or error text.

In PowerShell, from the Serat folder:

```powershell
cargo run --quiet --release -p refused-values -- 'C:\path\to\vault' | Set-Clipboard
```

Put your folder's path in single quotes, with no `\` at the end. If the path has an
apostrophe, write it twice: `'C:\Bob''s notes'`. The first run builds the tool and takes
a few minutes.

When it works, nothing is shown: the counts go to your clipboard, so that your prompt,
which holds your folder's path and user name, is not copied with them. **If anything is
shown, or what you paste does not begin with "Frontmatter values Serat cannot read", send
nothing and say only that it failed.** Otherwise paste the counts as they are. The
first line is "Frontmatter values Serat cannot read" and the last is "notes with a
false type"; send nothing below it. The count shows how many notes your vault has.

| Printed name | What it counts, for example |
|---|---|
| `nested` | a map or a list inside: `k:` with `a: 1` below it, `- - a` |
| `unquoted_link` | a list item `- [[Note]]` |
| `block_text` | `k: \|` or `k: >` with text below |
| `continued: plain or open flow list` | `k: one` with `two` indented below; `k: [a,` with `b]` below |
| `continued: quoted` | `k: "one` with `two"` indented below |
| `quote` | `k: "open` that never closes; `k: "a" b` |
| `syntax` | `k: @x`; list items `- &a x`, `- *a`, `- !tag x` |
| `keys with a space` | `due date: x` |
| `keys with a dot` | `a.b: x` |
| `quoted keys` | `"due": x` |
| `possible keys with another character` | `a/b: x`, `a(b): x` |
| `no space after the first colon` | `due:2026-01-01` |

- It skips what Serat skips. A folder that cannot be listed is skipped without a
  count.
- It does not download online-only files; it says how many notes it did not read.
- A list is counted by its items. One refused item in a list written over several
  lines loses the whole list.
- "False keys" are lines below a value that Serat reads today as properties of their
  own.
- Lines under a key that Serat does not accept are not counted by reason.
- A line with no space after the first colon is read today, and will be reported as
  unreadable.
- "Possible keys": a line of a quoted or `[...]` value that continues without
  indentation can look like a key, and is then counted as one.
