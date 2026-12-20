//! Markdown history comparison, adapted from Quiet's crates/core/src/diff.rs
//! (11f244a66ff7, MIT, Copyright (c) 2026 s1dashu; see THIRD_PARTY_NOTICES.txt).
use std::fmt::Write;

const MAX_LINES: usize = 1200;

/// Compare the selected version to the saved text, not to unsaved editor input.
pub(super) fn changes(before: &str, after: &str) -> String {
    if before == after {
        return "현재 저장본과 같습니다.".into();
    }
    let mut old = before.lines();
    let mut new = after.lines();
    let a: Vec<_> = old.by_ref().take(MAX_LINES).collect();
    let b: Vec<_> = new.by_ref().take(MAX_LINES).collect();
    let truncated = old.next().is_some() || new.next().is_some();
    let (n, m) = (a.len(), b.len());
    let width = m + 1;
    // The LCS length never exceeds MAX_LINES. Keep the table off the UI thread.
    let mut dp = vec![0u16; (n + 1) * width];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let at = i * width + j;
            dp[at] = if a[i] == b[j] {
                dp[at + width + 1] + 1
            } else {
                dp[at + width].max(dp[at + 1])
            };
        }
    }
    let mut preview = String::new();
    let (mut i, mut j, mut added, mut removed) = (0, 0, 0, 0);
    while i < n || j < m {
        let at = i * width + j;
        let (sign, number, line) = if i < n && j < m && a[i] == b[j] {
            i += 1;
            j += 1;
            continue;
        } else if j == m || (i < n && dp[at + width] >= dp[at + 1]) {
            i += 1;
            removed += 1;
            ('−', i, a[i - 1])
        } else {
            j += 1;
            added += 1;
            ('+', j, b[j - 1])
        };
        if added + removed <= 80 {
            let end = line.floor_char_boundary(320);
            let suffix = if end < line.len() { "…" } else { "" };
            writeln!(preview, "{sign} {number}  {}{suffix}", &line[..end]).unwrap();
        }
    }
    if added + removed > 80 {
        preview.push_str("… 변경 80줄까지만 표시");
    }
    if !truncated && added + removed == 0 {
        return "줄바꿈만 다릅니다.".into();
    }
    let scope = if truncated {
        " · 처음 1,200줄만 비교"
    } else {
        ""
    };
    format!("선택한 버전 → 현재 저장본 · 추가 {added}줄 · 삭제 {removed}줄{scope}\n{preview}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replacement_and_tail_have_distinct_line_numbers() {
        let result = changes("제목\n과거\n끝", "제목\n현재\n끝\n덧붙임");
        assert!(result.contains("− 2  과거\n+ 2  현재\n+ 4  덧붙임"));
        assert!(!result.contains("제목"));
    }
    #[test]
    fn a_long_change_is_explicitly_partial() {
        let result = changes(
            "",
            &format!("{}\n{}", "글".repeat(500), "한 줄\n".repeat(MAX_LINES)),
        );
        assert!(result.contains("처음 1,200줄만 비교") && result.contains("80줄까지만 표시"));
    }
}
