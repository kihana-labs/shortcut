use shortcut_sdk::{CommandSpec, ListItem};

/// Result of scoring a command against a user query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchScore {
    pub score: i32,
    pub exact_leader: bool,
}

/// Scores a command against `query`, prioritizing exact leader keys,
/// then leader prefixes, then title/subtitle/keyword fuzzy matches.
pub fn score_command(spec: &CommandSpec, query: &str) -> Option<MatchScore> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(MatchScore {
            score: 0,
            exact_leader: false,
        });
    }

    let mut best: Option<i32> = None;
    let mut exact_leader = false;

    if let Some(leader) = &spec.leader {
        let leader_lower = leader.to_lowercase();
        if leader_lower == q {
            exact_leader = true;
            best = Some(10_000);
        } else if leader_lower.starts_with(&q) {
            let penalty = (leader_lower.len() - q.len()) as i32 * 5;
            best = Some(best.map_or(5_000 - penalty, |b| b.max(5_000 - penalty)));
        }
    }

    if let Some(s) = fuzzy_score(&spec.title, &q) {
        best = Some(best.map_or(s + 1_000, |b| b.max(s + 1_000)));
    }

    if let Some(subtitle) = &spec.subtitle
        && let Some(s) = fuzzy_score(subtitle, &q)
    {
        best = Some(best.map_or(s + 300, |b| b.max(s + 300)));
    }

    for kw in &spec.keywords {
        if let Some(s) = fuzzy_score(kw, &q) {
            best = Some(best.map_or(s + 500, |b| b.max(s + 500)));
        }
    }

    best.map(|score| MatchScore {
        score,
        exact_leader,
    })
}

/// Scores a `ListItem` against a filter query in `FilterMode::CoreFuzzy`.
pub fn score_list_item(item: &ListItem, query: &str) -> Option<i32> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(0);
    }

    let mut best: Option<i32> = None;

    if let Some(s) = fuzzy_score(&item.title, &q) {
        best = Some(s + 1_000);
    }
    if let Some(subtitle) = &item.subtitle
        && let Some(s) = fuzzy_score(subtitle, &q)
    {
        best = Some(best.map_or(s + 300, |b| b.max(s + 300)));
    }
    for kw in &item.keywords {
        if let Some(s) = fuzzy_score(kw, &q) {
            best = Some(best.map_or(s + 500, |b| b.max(s + 500)));
        }
    }

    best
}

/// Lightweight, deterministic fuzzy subsequence scorer.
///
/// Higher score = stronger match:
/// - Exact match: 3000
/// - Prefix match: 2000 - length penalty
/// - Substring match: 1200 + word-boundary bonus
/// - Subsequence match: consecutive + boundary bonuses - gap penalties
pub fn fuzzy_score(haystack: &str, needle_lower: &str) -> Option<i32> {
    if needle_lower.is_empty() {
        return Some(0);
    }

    let hay_lower = haystack.to_lowercase();
    if hay_lower == needle_lower {
        return Some(3_000);
    }
    if hay_lower.starts_with(needle_lower) {
        let extra = (hay_lower.len() - needle_lower.len()).min(200) as i32;
        return Some(2_000 - extra);
    }
    if let Some(pos) = hay_lower.find(needle_lower) {
        let boundary = if pos == 0 || is_boundary(hay_lower.as_bytes()[pos - 1]) {
            250
        } else {
            0
        };
        return Some(1_200 + boundary - (pos.min(200) as i32));
    }

    let hay_chars: Vec<char> = hay_lower.chars().collect();
    let needle_chars: Vec<char> = needle_lower.chars().collect();

    let mut h_idx = 0;
    let mut score = 400i32;
    let mut prev_match: Option<usize> = None;

    for nc in needle_chars {
        let mut found = None;
        while h_idx < hay_chars.len() {
            if hay_chars[h_idx] == nc {
                found = Some(h_idx);
                h_idx += 1;
                break;
            }
            h_idx += 1;
        }
        let pos = found?;

        if pos == 0 || is_boundary_char(hay_chars[pos - 1]) {
            score += 45;
        }
        if let Some(prev) = prev_match {
            if pos == prev + 1 {
                score += 60;
            } else {
                score -= ((pos - prev - 1).min(20) as i32) * 4;
            }
        }
        prev_match = Some(pos);
    }

    score -= (hay_chars.len().min(100) as i32) / 2;
    Some(score.max(1))
}

fn is_boundary(byte: u8) -> bool {
    matches!(byte, b' ' | b'-' | b'_' | b'/' | b'.' | b':')
}

fn is_boundary_char(ch: char) -> bool {
    matches!(ch, ' ' | '-' | '_' | '/' | '.' | ':')
}
