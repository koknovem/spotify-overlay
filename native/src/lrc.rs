#[derive(Clone, Debug)]
pub struct LyricLine {
    pub time_ms: u64,
    pub text: String,
}

pub fn parse_lrc(lrc: &str) -> Vec<LyricLine> {
    let mut lines = Vec::new();
    for raw in lrc.lines() {
        let mut stamps = Vec::new();
        let mut rest = raw;
        while let Some(start) = rest.find('[') {
            let after = &rest[start + 1..];
            if let Some(end) = after.find(']') {
                let stamp = &after[..end];
                if let Some(time_ms) = parse_stamp(stamp) {
                    stamps.push(time_ms);
                }
                rest = &after[end + 1..];
            } else {
                break;
            }
        }
        if stamps.is_empty() {
            continue;
        }
        let text = strip_stamps(raw);
        for time_ms in stamps {
            lines.push(LyricLine {
                time_ms,
                text: text.clone(),
            });
        }
    }
    lines.sort_by_key(|line| line.time_ms);
    lines
}

pub fn line_progress(lines: &[LyricLine], index: usize, progress_ms: u64, duration_ms: u64) -> f32 {
    let Some(line) = lines.get(index) else {
        return 0.0;
    };
    if progress_ms < line.time_ms {
        return 0.0;
    }
    let end = lines
        .get(index + 1)
        .map(|next| next.time_ms)
        .unwrap_or(duration_ms)
        .max(line.time_ms + 1);
    ((progress_ms - line.time_ms) as f32 / (end - line.time_ms) as f32).clamp(0.0, 1.0)
}

pub fn line_index_at(lines: &[LyricLine], progress_ms: u64) -> isize {
    let mut index = -1;
    for (i, line) in lines.iter().enumerate() {
        if line.time_ms <= progress_ms {
            index = i as isize;
        } else {
            break;
        }
    }
    index
}

fn parse_stamp(stamp: &str) -> Option<u64> {
    let (minutes, rest) = stamp.split_once(':')?;
    let minutes: u64 = minutes.parse().ok()?;
    let (seconds, fraction) = match rest.split_once('.') {
        Some((seconds, fraction)) => (seconds, fraction),
        None => (rest, "0"),
    };
    let seconds: u64 = seconds.parse().ok()?;
    let mut frac = fraction.chars().take(3).collect::<String>();
    while frac.len() < 3 {
        frac.push('0');
    }
    let millis: u64 = frac.parse().ok()?;
    Some(minutes * 60_000 + seconds * 1_000 + millis)
}

fn strip_stamps(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '[' {
            let mut stamp = String::new();
            let mut closed = false;
            while let Some(next) = chars.next() {
                if next == ']' {
                    closed = true;
                    break;
                }
                stamp.push(next);
            }
            if closed && parse_stamp(&stamp).is_some() {
                continue;
            }
            out.push('[');
            out.push_str(&stamp);
            if closed {
                out.push(']');
            }
        } else {
            out.push(ch);
        }
    }
    out.trim().to_string()
}
