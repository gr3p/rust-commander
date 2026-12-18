//! Search and small text helpers for the built-in editor. Positions are char offsets, as GTK text iters count them.
//!
//! Search is tried in steps and stops at the first step that finds anything:
//! the text as typed (inside words too), then the text with case, accents and separators ignored
//! ("foobar" finds "foo_bar" and "FooBar", "sok" finds "sök"), then near misses with one or two letters wrong.

use regex::{Regex, RegexBuilder};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub case: bool,
    pub regex: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Exact,
    Loose,
    Close,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Found {
    pub hits: Vec<(usize, usize)>,
    pub tier: Tier,
}

// The looser steps build a copy of the text, so very long texts stop at the exact step.
const LOOSE_LIMIT: usize = 4_000_000;
const CLOSE_LIMIT: usize = 1_000_000;
const CLOSE_LONGEST: usize = 48;

pub fn compile(needle: &str, options: Options) -> Result<Regex, String> {
    let pattern = if options.regex { needle.to_string() } else { regex::escape(needle) };
    RegexBuilder::new(&pattern)
        .case_insensitive(!options.case)
        .multi_line(true)
        .build()
        .map_err(|err| err.to_string().lines().last().unwrap_or("invalid").trim().to_string())
}

/// Every match of `needle`, left to right, at most `limit`. An empty result is still `Ok`.
pub fn find_all(text: &str, needle: &str, options: Options, limit: usize) -> Result<Found, String> {
    let exact = Found { hits: Vec::new(), tier: Tier::Exact };
    if needle.is_empty() {
        return Ok(exact);
    }
    let pattern = compile(needle, options)?;
    let bytes: Vec<(usize, usize)> = pattern.find_iter(text).filter(|hit| !hit.is_empty()).take(limit).map(|hit| (hit.start(), hit.end())).collect();
    if !bytes.is_empty() || options.case || options.regex {
        return Ok(Found { hits: to_chars(text, &bytes), tier: Tier::Exact });
    }
    let wanted: Vec<char> = needle.chars().filter_map(fold).collect();
    if wanted.is_empty() || text.len() > LOOSE_LIMIT {
        return Ok(exact);
    }
    let (stream, origin) = folded(text);
    let loose = find_folded(&stream, &wanted, &origin, limit);
    if !loose.is_empty() {
        return Ok(Found { hits: loose, tier: Tier::Loose });
    }
    if wanted.len() < 4 || wanted.len() > CLOSE_LONGEST || stream.len() > CLOSE_LIMIT {
        return Ok(exact);
    }
    let errors = if wanted.len() >= 6 { 2 } else { 1 };
    let close = find_close(&stream, &wanted, &origin, errors, limit);
    Ok(Found { tier: if close.is_empty() { Tier::Exact } else { Tier::Close }, hits: close })
}

fn to_chars(text: &str, bytes: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let (mut at_byte, mut at_char) = (0, 0);
    let mut out = Vec::with_capacity(bytes.len());
    for &(start, end) in bytes {
        at_char += text[at_byte..start].chars().count();
        let len = text[start..end].chars().count();
        out.push((at_char, at_char + len));
        at_byte = start;
    }
    out
}

/// Lower case without accents, or `None` for what the loose search skips: blanks and separators.
pub fn fold(c: char) -> Option<char> {
    if c.is_whitespace() || matches!(c, '_' | '-' | '.' | '/' | '\\' | ':' | ',' | ';' | '\'' | '"' | '`') {
        return None;
    }
    let lower = c.to_lowercase().next().unwrap_or(c);
    Some(match lower {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' | 'æ' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'ď' | 'đ' | 'ð' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'į' | 'ı' => 'i',
        'ł' | 'ľ' | 'ĺ' => 'l',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' | 'œ' => 'o',
        'ŕ' | 'ř' => 'r',
        'ś' | 'š' | 'ş' | 'ß' => 's',
        'ť' | 'ţ' | 'þ' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' | 'ų' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        other => other,
    })
}

fn folded(text: &str) -> (Vec<char>, Vec<usize>) {
    let mut stream = Vec::with_capacity(text.len());
    let mut origin = Vec::with_capacity(text.len());
    for (at, c) in text.chars().enumerate() {
        if let Some(c) = fold(c) {
            stream.push(c);
            origin.push(at);
        }
    }
    (stream, origin)
}

fn find_folded(stream: &[char], wanted: &[char], origin: &[usize], limit: usize) -> Vec<(usize, usize)> {
    let mut hits = Vec::new();
    let mut at = 0;
    while at + wanted.len() <= stream.len() && hits.len() < limit {
        if stream[at..at + wanted.len()] == *wanted {
            hits.push((origin[at], origin[at + wanted.len() - 1] + 1));
            at += wanted.len();
        } else {
            at += 1;
        }
    }
    hits
}

// Approximate substring search: each match is within `errors` edits of the wanted text.
fn find_close(stream: &[char], wanted: &[char], origin: &[usize], errors: usize, limit: usize) -> Vec<(usize, usize)> {
    let m = wanted.len();
    let mut cost: Vec<usize> = (0..=m).collect();
    let mut start: Vec<usize> = vec![0; m + 1];
    let mut hits: Vec<(usize, usize, usize)> = Vec::new();
    for (j, &have) in stream.iter().enumerate() {
        let (mut diag_cost, mut diag_start) = (cost[0], start[0]);
        cost[0] = 0;
        start[0] = j + 1;
        for i in 1..=m {
            let (up_cost, up_start) = (cost[i], start[i]);
            let mut best = (diag_cost + usize::from(wanted[i - 1] != have), diag_start);
            if up_cost + 1 < best.0 {
                best = (up_cost + 1, up_start);
            }
            if cost[i - 1] + 1 < best.0 {
                best = (cost[i - 1] + 1, start[i - 1]);
            }
            diag_cost = up_cost;
            diag_start = up_start;
            cost[i] = best.0;
            start[i] = best.1;
        }
        if cost[m] <= errors && start[m] <= j {
            let found = (start[m], j + 1, cost[m]);
            match hits.last_mut() {
                Some(last) if found.0 < last.1 => {
                    if found.2 < last.2 {
                        *last = found;
                    }
                }
                _ => {
                    if hits.len() >= limit {
                        break;
                    }
                    hits.push(found);
                }
            }
        }
    }
    hits.into_iter().map(|(from, to, _)| (origin[from], origin[to - 1] + 1)).collect()
}

/// The bracket that pairs with the one at char `at`, as nano's To Bracket.
pub fn matching_bracket(text: &[char], at: usize) -> Option<usize> {
    const PAIRS: [(char, char); 4] = [('(', ')'), ('[', ']'), ('{', '}'), ('<', '>')];
    let here = *text.get(at)?;
    let (open, close, forward) = PAIRS.iter().find_map(|&(open, close)| {
        if here == open {
            Some((open, close, true))
        } else if here == close {
            Some((open, close, false))
        } else {
            None
        }
    })?;
    let mut depth = 0usize;
    let mut step = |i: usize| {
        let c = text[i];
        if c == open || c == close {
            if (c == open) == forward {
                depth += 1;
            } else {
                depth -= 1;
                if depth == 0 {
                    return true;
                }
            }
        }
        false
    };
    if forward {
        (at..text.len()).find(|&i| step(i))
    } else {
        (0..=at).rev().find(|&i| step(i))
    }
}

/// Nano's "line, column" answer. Lines and columns start at 1; a negative line counts from the end.
/// Returns zero-based line and column, the line clamped to the text.
pub fn parse_goto(answer: &str, lines: usize) -> Option<(usize, Option<usize>)> {
    let answer = answer.trim();
    let (line, column) = match answer.split_once([',', ' ', ':']) {
        Some((line, column)) => (line.trim(), Some(column.trim())),
        None => (answer, None),
    };
    let lines = lines.max(1) as i64;
    let line: i64 = line.parse().ok()?;
    let line = match line {
        0 => return None,
        n if n < 0 => (lines + n).max(0),
        n => n.min(lines) - 1,
    };
    let column = match column.filter(|column| !column.is_empty()) {
        Some(column) => Some(column.parse::<usize>().ok().filter(|column| *column > 0)? - 1),
        None => None,
    };
    Some((line as usize, column))
}

/// One step of indentation for this text: a tab when lines start with tabs, else the smallest space indent.
pub fn indent_unit(text: &str) -> String {
    let mut smallest = None;
    for line in text.lines().take(2000) {
        if line.starts_with('\t') {
            return "\t".to_string();
        }
        let spaces = line.chars().take_while(|c| *c == ' ').count();
        if spaces > 0 && line.len() > spaces {
            smallest = Some(smallest.map_or(spaces, |s: usize| s.min(spaces)));
        }
    }
    " ".repeat(smallest.unwrap_or(4).clamp(2, 8))
}

/// How many chars at the start of `line` one unindent step removes.
pub fn unindent_len(line: &str, unit: &str) -> usize {
    if line.starts_with('\t') {
        return 1;
    }
    let width = if unit == "\t" { 4 } else { unit.len() };
    line.chars().take(width).take_while(|c| *c == ' ').count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(text: &str, needle: &str) -> (Vec<(usize, usize)>, Tier) {
        let found = find_all(text, needle, Options::default(), 1000).unwrap();
        (found.hits, found.tier)
    }

    #[test]
    fn finds_inside_words_ignoring_case() {
        assert_eq!(hits("Unhappy HAPPINESS", "happ"), (vec![(2, 6), (8, 12)], Tier::Exact));
        let sensitive = find_all("Happy happy", "happy", Options { case: true, regex: false }, 10).unwrap();
        assert_eq!(sensitive.hits, vec![(6, 11)]);
    }

    #[test]
    fn offsets_count_chars_not_bytes() {
        assert_eq!(hits("åäö åäö", "äö"), (vec![(1, 3), (5, 7)], Tier::Exact));
    }

    #[test]
    fn falls_back_to_ignoring_accents_and_separators() {
        assert_eq!(hits("let foo_bar = 1;", "foobar"), (vec![(4, 11)], Tier::Loose));
        assert_eq!(hits("fn makeNewFile()", "new file"), (vec![(7, 14)], Tier::Loose));
        assert_eq!(hits("Sök här", "sok"), (vec![(0, 3)], Tier::Loose));
    }

    #[test]
    fn falls_back_to_near_misses() {
        assert_eq!(hits("the receive buffer", "recieve"), (vec![(4, 11)], Tier::Close));
        assert_eq!(hits("abc", "abcx"), (vec![(0, 3)], Tier::Close));
        assert_eq!(hits("transport", "trasnport"), (vec![(0, 9)], Tier::Close));
        assert!(hits("nothing like it", "zzzz").0.is_empty());
    }

    #[test]
    fn regex_mode_and_its_errors() {
        let found = find_all("a1 b22 c", r"\d+", Options { case: false, regex: true }, 10).unwrap();
        assert_eq!(found.hits, vec![(1, 2), (4, 6)]);
        assert!(find_all("x", "(", Options { case: false, regex: true }, 10).is_err());
        assert!(find_all("(x)", "(", Options::default(), 10).unwrap().hits == vec![(0, 1)]);
    }

    #[test]
    fn brackets_pair_up_with_nesting() {
        let text: Vec<char> = "f(a[1], (b))".chars().collect();
        assert_eq!(matching_bracket(&text, 1), Some(11));
        assert_eq!(matching_bracket(&text, 11), Some(1));
        assert_eq!(matching_bracket(&text, 3), Some(5));
        assert_eq!(matching_bracket(&text, 0), None);
    }

    #[test]
    fn goto_reads_line_and_column() {
        assert_eq!(parse_goto("3", 10), Some((2, None)));
        assert_eq!(parse_goto("3,7", 10), Some((2, Some(6))));
        assert_eq!(parse_goto("99", 10), Some((9, None)));
        assert_eq!(parse_goto("-1", 10), Some((9, None)));
        assert_eq!(parse_goto("0", 10), None);
        assert_eq!(parse_goto("x", 10), None);
        assert_eq!(parse_goto("2,0", 10), None);
    }

    #[test]
    fn indent_follows_the_file() {
        assert_eq!(indent_unit("a\n\tb\n"), "\t");
        assert_eq!(indent_unit("a\n  b\n    c\n"), "  ");
        assert_eq!(indent_unit("plain"), "    ");
        assert_eq!(unindent_len("      x", "    "), 4);
        assert_eq!(unindent_len("\tx", "    "), 1);
        assert_eq!(unindent_len(" x", "    "), 1);
    }
}
