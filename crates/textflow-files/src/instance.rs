//! The writer leaves the first instance unsuffixed and emits decimal ordinals
//! from two onward. A suffix alone never establishes a table's identity.

/// Split a repeated table only when the caller recognizes its producer.
/// Keep unknown keys (including plugin names) intact. The ordinal is borrowed
/// verbatim for filenames, after validating its spelling and machine range.
pub fn split_result_key(key: &str, is_known: impl FnOnce(&str) -> bool) -> (&str, Option<&str>) {
    if let Some((base, ordinal)) = candidate(key)
        && is_known(base)
    {
        (base, Some(ordinal))
    } else {
        (key, None)
    }
}

// Closed match tables (metric and chart dispatch) recognize the candidate
// themselves. Their fallback must never treat this as a plugin's actual key.
pub(super) fn candidate(key: &str) -> Option<(&str, &str)> {
    key.rsplit_once("__").filter(|(base, n)| {
        !base.is_empty() && !n.starts_with(['0', '+']) && n.parse::<usize>().is_ok_and(|i| i > 1)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suffixes_require_a_known_table_and_a_canonical_ordinal() {
        let known = |base: &str| base == "frequency_table";
        assert_eq!(
            split_result_key("frequency_table__17", known),
            ("frequency_table", Some("17"))
        );
        for key in [
            "frequency_table",
            "frequency_table__",
            "frequency_table__0",
            "frequency_table__1",
            "frequency_table__02",
            "frequency_table__+2",
            "frequency_table__2__3",
            "frequency_table__18446744073709551616",
            "frequency_table__2/",
            "plugin__2",
        ] {
            assert_eq!(split_result_key(key, known), (key, None));
        }
    }
}
