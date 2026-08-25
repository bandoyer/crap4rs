//! Scores a function against the instrumented lines within its span.

use crate::complexity::MethodInfo;
use crate::lcov::LineHits;

#[derive(Debug, Clone, PartialEq)]
pub struct CrapScore {
    pub method: MethodInfo,
    pub coverage: f64,
    pub instrumented_lines: u32,
    pub crap: f64,
}

pub fn formula(complexity: u32, coverage: f64) -> f64 {
    let complexity = complexity as f64;
    complexity.powi(2) * (1.0 - coverage).powi(3) + complexity
}

pub fn score(method: MethodInfo, line_hits: Option<&LineHits>) -> CrapScore {
    let (instrumented, covered) = coverage_counts(&method, line_hits);
    let coverage = if instrumented == 0 {
        0.0
    } else {
        covered as f64 / instrumented as f64
    };
    CrapScore {
        crap: formula(method.complexity, coverage),
        method,
        coverage,
        instrumented_lines: instrumented,
    }
}

fn coverage_counts(method: &MethodInfo, line_hits: Option<&LineHits>) -> (u32, u32) {
    let Some(hits) = line_hits else { return (0, 0) };
    let in_span = hits
        .iter()
        .filter(|(line, _)| (method.start_line..=method.end_line).contains(line));
    let mut instrumented = 0;
    let mut covered = 0;
    for (_, hit_count) in in_span {
        instrumented += 1;
        if *hit_count > 0 {
            covered += 1;
        }
    }
    (instrumented, covered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn method(complexity: u32) -> MethodInfo {
        MethodInfo {
            file: "x.rs".into(),
            name: "f".into(),
            start_line: 10,
            end_line: 20,
            complexity,
        }
    }

    #[test]
    fn formula_matches_the_published_definition() {
        assert_eq!(formula(5, 0.0), 30.0);
        assert_eq!(formula(5, 1.0), 5.0);
        assert!((formula(4, 0.5) - 6.0).abs() < 1e-9);
    }

    #[test]
    fn scores_only_lines_within_the_method_span() {
        let hits: LineHits = HashMap::from([(9, 5), (10, 1), (11, 0), (12, 3), (21, 0)]);
        let scored = score(method(2), Some(&hits));
        assert_eq!(scored.instrumented_lines, 3);
        assert!((scored.coverage - 2.0 / 3.0).abs() < 1e-9);
    }

    #[test]
    fn no_coverage_data_means_zero_coverage() {
        let scored = score(method(3), None);
        assert_eq!(scored.instrumented_lines, 0);
        assert_eq!(scored.coverage, 0.0);
        assert_eq!(scored.crap, formula(3, 0.0));
    }
}
