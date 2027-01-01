//! The units of a profile that probe 10 takes out one at a time. It runs on every system,
//! so it is tested without a Mac.

/// The top-level lists of a profile, or the items of one, comments left out.
fn lists(text: &str) -> Vec<&str> {
    let (mut found, mut depth, mut start, mut comment, mut quoted) =
        (Vec::new(), 0, 0, false, false);
    for (i, c) in text.char_indices() {
        match c {
            '\n' => comment = false,
            _ if comment => {}
            '"' => quoted = !quoted,
            _ if quoted => {}
            ';' => comment = true,
            '(' => {
                if depth == 0 {
                    start = i;
                }
                depth += 1;
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    found.push(&text[start..=i]);
                }
            }
            _ => {}
        }
    }
    found
}

/// Each `allow` line, and each path or name of one that has more than one, as the profile
/// without it. Taking out a rule's only filter would widen it, so that is the whole line.
pub fn without_each(text: &str) -> Vec<(String, String)> {
    let forms = lists(text);
    let rebuild = |skip: usize, instead: Option<String>| {
        let mut out = String::new();
        for (i, form) in forms.iter().enumerate() {
            if i != skip {
                out.push_str(form);
            } else if let Some(instead) = &instead {
                out.push_str(instead);
            }
            out.push('\n');
        }
        out
    };
    let mut all = Vec::new();
    for (i, form) in forms.iter().enumerate() {
        if !form.starts_with("(allow") {
            continue;
        }
        let one_line = form.split_whitespace().collect::<Vec<_>>().join(" ");
        all.push((one_line.clone(), rebuild(i, None)));
        let filters = lists(&form[1..form.len() - 1]);
        if filters.len() > 1 {
            let verb = one_line.split(" (").next().unwrap_or_default();
            for filter in &filters {
                let fewer = form.replacen(filter, "", 1);
                all.push((format!("{verb} {filter}"), rebuild(i, Some(fewer))));
            }
        }
    }
    all
}
