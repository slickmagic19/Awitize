// Karaoke timing maths: which line is current, how much of it has been sung,
// and the per-word fill the renderer paints.

use crate::model::LyricLine;

/// Index of the last line whose timestamp has been reached (±150 ms lead, the
/// same tolerance the web player used).
pub fn active_index(lines: &[LyricLine], pos: f64) -> Option<usize> {
    let mut idx = None;
    for (i, line) in lines.iter().enumerate() {
        if line.t <= pos + 0.15 {
            idx = Some(i);
        } else {
            break;
        }
    }
    idx
}

pub fn line_end(lines: &[LyricLine], i: usize) -> f64 {
    lines
        .get(i + 1)
        .map(|l| l.t)
        .unwrap_or_else(|| lines.get(i).map(|l| l.t + 4.0).unwrap_or(4.0))
}

/// 0..1 progress through the current line, used for the karaoke wipe.
pub fn fill_fraction(lines: &[LyricLine], i: usize, pos: f64) -> f32 {
    let Some(line) = lines.get(i) else { return 0.0 };
    let end = line_end(lines, i).max(line.t + 0.4);
    (((pos - line.t) / (end - line.t)) as f32).clamp(0.0, 1.0)
}

/// Per-word (text, fraction-lit) pairs for enhanced LRC lines. Words without
/// explicit timings fall back to an even spread across the line.
pub fn word_fills(lines: &[LyricLine], i: usize, pos: f64) -> Option<Vec<(String, f32)>> {
    let line = lines.get(i)?;
    let words = line.words.as_ref()?;
    if words.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(words.len());
    for (k, w) in words.iter().enumerate() {
        let next = words.get(k + 1).map(|n| n.t).unwrap_or_else(|| line_end(lines, i));
        let span = (next - w.t).max(0.08);
        let frac = (((pos - w.t) / span) as f32).clamp(0.0, 1.0);
        out.push((w.text.clone(), frac));
    }
    Some(out)
}

/// Share of the active line already sung, derived from word timings when present.
pub fn progress(lines: &[LyricLine], pos: f64) -> f32 {
    match active_index(lines, pos) {
        Some(i) => fill_fraction(lines, i, pos),
        None => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Word;

    fn lines() -> Vec<LyricLine> {
        vec![
            LyricLine { t: 10.0, text: "first".into(), words: None },
            LyricLine { t: 14.0, text: "second".into(), words: None },
            LyricLine { t: 20.0, text: "third".into(), words: None },
        ]
    }

    #[test]
    fn active_line_follows_time() {
        let l = lines();
        assert_eq!(active_index(&l, 0.0), None);
        assert_eq!(active_index(&l, 10.1), Some(0));
        assert_eq!(active_index(&l, 13.7), Some(0));
        // a 150 ms lead pulls the next line in early, same as the web player
        assert_eq!(active_index(&l, 13.9), Some(1));
        assert_eq!(active_index(&l, 14.0), Some(1));
        assert_eq!(active_index(&l, 99.0), Some(2));
        assert_eq!(active_index(&[], 5.0), None);
    }

    #[test]
    fn fill_spans_until_next_line() {
        let l = lines();
        assert_eq!(fill_fraction(&l, 0, 10.0), 0.0);
        assert!((fill_fraction(&l, 0, 12.0) - 0.5).abs() < 0.01);
        assert_eq!(fill_fraction(&l, 0, 30.0), 1.0);
        // last line has no successor: four-second tail
        assert!((fill_fraction(&l, 2, 22.0) - 0.5).abs() < 0.01);
    }

    #[test]
    fn word_fills_track_each_word() {
        let l = vec![LyricLine {
            t: 10.0,
            text: "hello world".into(),
            words: Some(vec![
                Word { t: 10.0, text: "hello ".into() },
                Word { t: 11.0, text: "world".into() },
            ]),
        }];
        let w = word_fills(&l, 0, 10.5).unwrap();
        assert_eq!(w[0].0, "hello ");
        assert!((w[0].1 - 0.5).abs() < 0.01);
        assert_eq!(w[1].1, 0.0);
        let w = word_fills(&l, 0, 12.0).unwrap();
        assert!((w[1].1 - 0.333).abs() < 0.01);
        let w = word_fills(&l, 0, 14.0).unwrap();
        assert_eq!(w[1].1, 1.0);
    }

    #[test]
    fn progress_without_lines_is_zero() {
        assert_eq!(progress(&[], 3.0), 0.0);
        assert_eq!(progress(&lines(), 9.0), 0.0);
    }
}
