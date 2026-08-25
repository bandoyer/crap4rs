//! Parses the SF/DA subset of lcov needed to join source lines to hit counts.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

pub type LineHits = HashMap<u32, u64>;
pub type FileHits = HashMap<String, LineHits>;

pub fn parse(lcov_text: &str) -> FileHits {
    let mut files = FileHits::new();
    let mut current: Option<String> = None;

    for raw_line in lcov_text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if let Some(source_file) = line.strip_prefix("SF:") {
            let key = normalize_path(source_file);
            files.entry(key.clone()).or_default();
            current = Some(key);
        } else if let Some(data) = line.strip_prefix("DA:") {
            if let Some(key) = &current {
                merge_data_line(files.get_mut(key).expect("current tracks files"), data);
            }
        } else if line == "end_of_record" {
            current = None;
        }
    }

    files
}

/// Parse each tracefile independently, then merge with max hits per line.
/// Concatenating files without trailing newlines can fuse end_of_record to
/// the next SF record and lose coverage.
pub fn parse_many<'a>(lcov_texts: impl IntoIterator<Item = &'a str>) -> FileHits {
    let mut merged = FileHits::new();
    for text in lcov_texts {
        for (file, lines) in parse(text) {
            let target = merged.entry(file).or_default();
            for (line, hits) in lines {
                let entry = target.entry(line).or_insert(0);
                *entry = (*entry).max(hits);
            }
        }
    }
    merged
}

/// Absolutize (against the current directory) and lexically normalize a path
/// without touching the filesystem, so tracefile paths for files that no
/// longer exist still join against source paths.
pub fn normalize_path(path: &str) -> String {
    let forward = path.replace('\\', "/");
    let joined = if Path::new(&forward).is_absolute() {
        PathBuf::from(&forward)
    } else {
        std::env::current_dir().unwrap_or_default().join(&forward)
    };
    let mut out = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out.to_string_lossy().replace('\\', "/")
}

/// Hits for a source path: an exact normalized match, otherwise the single
/// tracefile entry sharing at least two trailing path segments.
pub fn for_file<'a>(files: &'a FileHits, source_path: &str) -> Option<&'a LineHits> {
    let normalized = normalize_path(source_path);
    if let Some(hits) = files.get(&normalized) {
        return Some(hits);
    }

    let mut matches = files
        .iter()
        .filter(|(path, _)| shared_suffix_segments(path, &normalized) >= 2);
    match (matches.next(), matches.next()) {
        (Some((_, hits)), None) => Some(hits),
        _ => None,
    }
}

fn merge_data_line(current: &mut LineHits, data: &str) {
    let mut fields = data.splitn(3, ',');
    let (Some(line_text), Some(hits_text)) = (fields.next(), fields.next()) else {
        return;
    };
    let (Ok(line), Ok(hits)) = (line_text.parse::<u32>(), hits_text.parse::<u64>()) else {
        return;
    };
    let entry = current.entry(line).or_insert(0);
    *entry = (*entry).max(hits);
}

fn shared_suffix_segments(first: &str, second: &str) -> usize {
    first
        .rsplit('/')
        .zip(second.rsplit('/'))
        .take_while(|(a, b)| a == b)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sf_and_da_records() {
        let files = parse("SF:/a/b.rs\nDA:1,3\nDA:2,0\nend_of_record\n");
        let hits = files.get("/a/b.rs").unwrap();
        assert_eq!(hits.get(&1), Some(&3));
        assert_eq!(hits.get(&2), Some(&0));
    }

    #[test]
    fn handles_crlf_and_malformed_da_lines() {
        let files = parse("SF:/a/b.rs\r\nDA:1,2\r\nDA:junk\nDA:3\nDA:-1,5\nend_of_record\n");
        let hits = files.get("/a/b.rs").unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits.get(&1), Some(&2));
    }

    #[test]
    fn ignores_da_outside_a_record() {
        let files = parse("DA:1,1\nSF:/a/b.rs\nend_of_record\nDA:2,1\n");
        assert!(files.get("/a/b.rs").unwrap().is_empty());
    }

    #[test]
    fn tolerates_trailing_checksum_field() {
        let files = parse("SF:/a/b.rs\nDA:4,7,abcdef\nend_of_record\n");
        assert_eq!(files.get("/a/b.rs").unwrap().get(&4), Some(&7));
    }

    #[test]
    fn parse_many_takes_max_hits_per_line() {
        let merged = parse_many([
            "SF:/a/b.rs\nDA:1,1\nDA:2,5\nend_of_record\n",
            "SF:/a/b.rs\nDA:1,4\nDA:2,0\nDA:3,2\nend_of_record\n",
        ]);
        let hits = merged.get("/a/b.rs").unwrap();
        assert_eq!(hits.get(&1), Some(&4));
        assert_eq!(hits.get(&2), Some(&5));
        assert_eq!(hits.get(&3), Some(&2));
    }

    #[test]
    fn normalize_resolves_dot_segments_and_backslashes() {
        assert_eq!(normalize_path("/a/./b/../c\\d.rs"), "/a/c/d.rs");
    }

    #[test]
    fn for_file_matches_exactly_then_by_unique_suffix() {
        let files = parse("SF:/ci/build/src/x.rs\nDA:1,1\nend_of_record\n");
        assert!(for_file(&files, "/ci/build/src/x.rs").is_some());
        assert!(for_file(&files, "/local/checkout/src/x.rs").is_some());
        assert!(for_file(&files, "/local/other/y.rs").is_none());
    }

    #[test]
    fn for_file_refuses_ambiguous_suffix_matches() {
        let files = parse(
            "SF:/one/src/x.rs\nDA:1,1\nend_of_record\nSF:/two/src/x.rs\nDA:1,1\nend_of_record\n",
        );
        assert!(for_file(&files, "/elsewhere/src/x.rs").is_none());
    }
}
