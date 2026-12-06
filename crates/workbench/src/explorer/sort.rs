//! The Explorer's default order. Matches Code-OSS's compareFileNamesDefault through a golden fixture.
use icu_collator::options::CollatorOptions;
use icu_collator::preferences::CollationNumericOrdering;
use icu_collator::{CollatorBorrowed, CollatorPreferences};
use std::cmp::Ordering;

/// Natural (numeric) collation of the root locale, then the shorter name first when collation calls them equal.
pub fn compare_file_names(a: &str, b: &str) -> Ordering {
    thread_local! { // the collator is not Sync; one per thread is cheap
        static COLLATOR: CollatorBorrowed<'static> = {
            let mut prefs = CollatorPreferences::default();
            prefs.numeric_ordering = Some(CollationNumericOrdering::True);
            icu_collator::Collator::try_new(prefs, CollatorOptions::default()).expect("root collation data is compiled in")
        };
    }
    COLLATOR.with(|c| c.compare(a, b)).then_with(|| a.encode_utf16().count().cmp(&b.encode_utf16().count()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_matches_code_oss() {
        let golden: serde_json::Value = serde_json::from_str(include_str!("../../tests/golden/compare-names.json")).unwrap();
        let strings = |k: &str| -> Vec<String> { golden[k].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect() };
        let mut names = strings("names");
        assert!(names.len() >= 40);
        // reverse first so a sort that leaves the input alone cannot pass by luck
        names.reverse();
        names.sort_by(|a, b| compare_file_names(a, b));
        let want = strings("sorted");
        assert_eq!(names.iter().zip(&want).filter(|(a, b)| a != b).count(), 0, "got {names:?}\nwant {want:?}");
    }
}
